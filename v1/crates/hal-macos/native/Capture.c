/* One fixed-receiver collector: raw HID reports and encoded voice, no decoding,
 * keyboard injection, shell, file paths or arbitrary USB commands from clients.
 * Spawned only by the authenticated root service. stdin: S=start T=stop X=exit. */
#include <libusb.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t stopping;
static double clock_now(void) {
    struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}
static void interrupted(int signal_number) { (void)signal_number; stopping = 1; }
static void error(const char *operation, int code) {
    printf("{\"type\":\"error\",\"message\":\"collector %s: %s (%d)\"}\n",
           operation, libusb_error_name(code), code);
}
static void trace(const char *event, int phase, int code) {
    printf("{\"type\":\"debug\",\"event\":\"%s\",\"phase\":%d,\"code\":%d}\n", event, phase, code);
}
/* Control frames only (never key reports or audio); 16 bytes so link-state frames (01 86 …)
 * and sync answers show the remote id and reason they carry. */
static void trace_bytes(const char *event, int phase, const unsigned char *bytes) {
    printf("{\"type\":\"debug\",\"event\":\"%s\",\"phase\":%d,\"code\":0,\"hex\":\"", event, phase);
    for (int i = 0; i < 16; ++i) printf("%02x", bytes[i]);
    puts("\"}");
}
static void packet(const char *type, int interface, const unsigned char *bytes, int length) {
    printf("{\"type\":\"%s\",\"interface\":%d,\"hex\":\"", type, interface);
    for (int i = 0; i < length; ++i) printf("%02x", bytes[i]);
    puts("\"}");
}
/* The voice interface's OUT pipe, taken from the descriptor: receiver batch XFDAG01_B has
 * bulk 0x05, XFDA400_B has interrupt 0x03 (its audio comes in on interrupt 0x82, not 0x84). */
static unsigned char voice_out_ep = 0x05;
static int voice_out_type = LIBUSB_TRANSFER_TYPE_BULK;
static int send_frame_timeout(libusb_device_handle *handle, int report, int code, int arg1, int arg2,
                              int traced, unsigned int timeout_ms) {
    unsigned char bytes[64] = {(unsigned char)report, (unsigned char)code, (unsigned char)arg1, (unsigned char)arg2};
    int transferred = 0;
    int rc = voice_out_type == LIBUSB_TRANSFER_TYPE_BULK
        ? libusb_bulk_transfer(handle, voice_out_ep, bytes, sizeof bytes, &transferred, timeout_ms)
        : libusb_interrupt_transfer(handle, voice_out_ep, bytes, sizeof bytes, &transferred, timeout_ms);
    if (traced) trace_bytes("voice_command", 0, bytes);
    return rc ? rc : transferred == 64 ? 0 : LIBUSB_ERROR_IO;
}
static int send_frame(libusb_device_handle *handle, int report, int code, int arg1, int arg2, int traced) {
    return send_frame_timeout(handle, report, code, arg1, arg2, traced, 1000);
}
static int send_command(libusb_device_handle *handle, int code, int arg1, int arg2, int traced) {
    return send_frame(handle, 1, code, arg1, arg2, traced);
}
static int command(libusb_device_handle *handle, int code, int arg1, int arg2) {
    return send_command(handle, code, arg1, arg2, 1);
}
static int command_timeout(libusb_device_handle *handle, int code, int arg1, int arg2, unsigned int timeout_ms) {
    return send_frame_timeout(handle, 1, code, arg1, arg2, 1, timeout_ms);
}
static int is_audio_filler(const unsigned char *bytes) {
    return bytes[46] == 0xff && bytes[47] == 0xff && bytes[48] == 0xff && bytes[49] == 0xff;
}
static int is_0601_audio_end(const unsigned char *bytes, int length) {
    return length >= 4 && bytes[0] == 1 && bytes[1] == 0x81
        && (bytes[2] & 0x0f) == 0 && bytes[3] == 0xff;
}
#define IDLE_SYNC_SECONDS 10.0
#define IDLE_SYNC_0601_SECONDS 5.0
#define VOICE_NO_AUDIO_TIMEOUT_S 2.0
#define VOICE_RELEASE_GAP_S 0.45
#define VOICE_0601_RELEASE_GAP_S 3.0
#define VOICE_KEEPALIVE_TIMEOUT_MS 150
#define VOICE_STOP_TIMEOUT_MS 250
#define DESCRIPTOR_ATTEMPTS 4
#define DESCRIPTOR_TIMEOUT_MS 2000
#define DESCRIPTOR_RETRY_PAUSE_US 300000
typedef struct {
    unsigned char endpoint, type, interface;
    uint16_t size;
    struct libusb_transfer *transfer;
    unsigned char buffer[64];
    int active, completed, stalls, io_errors;
    double retry_after;
} Reader;

static void received(struct libusb_transfer *transfer) {
    Reader *reader = transfer->user_data;
    reader->active = 0;
    reader->completed = 1;
}

static int submit_reader(Reader *reader) {
    reader->completed = 0;
    int rc = libusb_submit_transfer(reader->transfer);
    if (!rc) reader->active = 1;
    return rc;
}

static int transfer_error(enum libusb_transfer_status status) {
    switch (status) {
        case LIBUSB_TRANSFER_COMPLETED: return 0;
        case LIBUSB_TRANSFER_TIMED_OUT: return 0;
        case LIBUSB_TRANSFER_NO_DEVICE: return LIBUSB_ERROR_NO_DEVICE;
        case LIBUSB_TRANSFER_STALL: return LIBUSB_ERROR_PIPE;
        case LIBUSB_TRANSFER_OVERFLOW: return LIBUSB_ERROR_OVERFLOW;
        default: return LIBUSB_ERROR_IO;
    }
}

static void stop_readers(libusb_context *context, Reader *readers, int count) {
    for (int i = 0; i < count; ++i)
        if (readers[i].active) libusb_cancel_transfer(readers[i].transfer);
    double deadline = clock_now() + 2;
    for (;;) {
        int active = 0;
        for (int i = 0; i < count; ++i) active += readers[i].active;
        if (!active) break;
        if (clock_now() > deadline) {
            error("cancel reads; unplug receiver", LIBUSB_ERROR_TIMEOUT);
            _exit(1);
        }
        struct timeval wait = {0, 20000};
        libusb_handle_events_timeout(context, &wait);
    }
    for (int i = 0; i < count; ++i)
        if (readers[i].transfer) libusb_free_transfer(readers[i].transfer);
}

static int report_length(const struct libusb_interface_descriptor *interface) {
    const unsigned char *extra = interface->extra;
    int remaining = interface->extra_length;
    while (remaining >= 2) {
        int length = extra[0];
        if (length < 2 || length > remaining) return -1;
        if (extra[1] == 0x21) {
            if (length < 6 || 6 + 3 * extra[5] > length) return -1;
            for (int i = 0; i < extra[5]; ++i) {
                const unsigned char *entry = extra + 6 + 3*i;
                if (entry[0] == 0x22) {
                    int size = entry[1] | (entry[2] << 8);
                    return size > 0 && size <= 1024 ? size : -1;
                }
            }
            return -1;
        }
        extra += length; remaining -= length;
    }
    return -1;
}

int main(int argc, char **argv) {
    (void)argv;
    pid_t parent = getppid();
    if (argc != 1 || geteuid() != 0 || parent <= 1) return 78;
    signal(SIGTERM, interrupted); signal(SIGINT, interrupted);
    signal(SIGPIPE, SIG_IGN); setbuf(stdout, NULL);
    if (fcntl(STDIN_FILENO, F_SETFL, O_NONBLOCK) < 0) return 78;
    libusb_context *context = NULL;
    libusb_device_handle *handle = NULL;
    struct libusb_config_descriptor *config = NULL;
    int detached = 0, claimed[5] = {0}, descriptor_ok[5] = {0}, phase = 0, rc = libusb_init(&context);
    const char *operation = "initialize";
    Reader readers[8] = {0}; int reader_count = 0, seen[5] = {0}, voice_in = 0, voice_out = 0;
    int report_lengths[5] = {0};
    int key_descriptors_ok = 0, last_desc_err = LIBUSB_ERROR_IO, last_desc_iface = 0;
    char descriptor_operation[80];
    char claim_operation[48];
    double deadline = 0, keepalive = 0, idle_sync = 0, session_start = 0, last_audio = 0;
    int idle_failures = 0, implicit_stream = 0, ignored_audio_logged = 0;
    uint16_t open_pid = 0x0602;
    int is_pid_0601 = 0;
    if (rc) { error(operation, rc); return 1; }
    handle = libusb_open_device_with_vid_pid(context, 0x0416, 0x0602);
    if (!handle) {
        handle = libusb_open_device_with_vid_pid(context, 0x0416, 0x0601);
        if (handle) {
            open_pid = 0x0601;
            is_pid_0601 = 1;
        }
    }
    operation = "open receiver";
    if (!handle) { rc = LIBUSB_ERROR_NO_DEVICE; goto cleanup; }

    /* Never set_configuration / reset / re-enumerate here: forcing macOS to rebuild the
     * receiver tears down its IOHIDFamily objects while other clients may be using them.
     * An unconfigured receiver (LIBUSB_ERROR_NOT_FOUND) is reported so the user replugs it. */
    operation = "read configuration";
    rc = libusb_get_active_config_descriptor(libusb_get_device(handle), &config);
    if (rc) goto cleanup;

    operation = "validate configuration";
    rc = LIBUSB_ERROR_NOT_SUPPORTED;
    /* Every rejection below names its reason so an exported log shows which batch difference
     * stopped it (Issue #26: all of them used to collapse into one "-12"). */
    if (config->bNumInterfaces != 5) { trace("layout_interface_count", config->bNumInterfaces, rc); goto cleanup; }
    for (int i = 0; i < config->bNumInterfaces; ++i) {
        const struct libusb_interface *group = &config->interface[i];
        for (int a = 0; a < group->num_altsetting; ++a) {
            const struct libusb_interface_descriptor *iface = &group->altsetting[a];
            if (iface->bAlternateSetting) continue;
            int number = iface->bInterfaceNumber;
            printf("{\"type\":\"debug\",\"event\":\"layout_interface\",\"phase\":%d,\"code\":0,"
                   "\"class\":%d,\"report_length\":%d,\"endpoints\":\"",
                   number, iface->bInterfaceClass, report_length(iface));
            for (int e = 0; e < iface->bNumEndpoints; ++e)
                printf("%s%02x/%d/%d", e ? " " : "", iface->endpoint[e].bEndpointAddress,
                       iface->endpoint[e].bmAttributes & 3, iface->endpoint[e].wMaxPacketSize);
            puts("\"}");
            if (number > 4 || seen[number] || iface->bInterfaceClass != 3) {
                trace("layout_interface_rejected", number, rc); goto cleanup;
            }
            seen[number] = 1;
            report_lengths[number] = report_length(iface);
            int has_in = 0;
            for (int e = 0; e < iface->bNumEndpoints; ++e) has_in |= iface->endpoint[e].bEndpointAddress & 0x80;
            /* A placeholder interface with no IN pipe and no HID descriptor carries nothing to read
             * (reported on an XFDA400_B unit with 0-endpoint interfaces 0 and 2): skip it. */
            if (report_lengths[number] < 0 && !has_in) report_lengths[number] = 0;
            if (report_lengths[number] < 0) { trace("layout_report_length", number, rc); goto cleanup; }
            for (int e = 0; e < iface->bNumEndpoints; ++e) {
                const struct libusb_endpoint_descriptor *ep = &iface->endpoint[e];
                int type = ep->bmAttributes & 3;
                /* Any 64-byte bulk/interrupt pipe on interface 3: batches use different addresses. */
                if (number == 3 && (ep->bEndpointAddress & 0x80) && (type == 2 || type == 3) && ep->wMaxPacketSize == 64) voice_in = 1;
                if (number == 3 && !(ep->bEndpointAddress & 0x80) && (type == 2 || type == 3) && ep->wMaxPacketSize == 64 && !voice_out) {
                    voice_out = 1;
                    voice_out_ep = ep->bEndpointAddress;
                    voice_out_type = type;
                }
                if (!(ep->bEndpointAddress & 0x80)) continue;
                if (reader_count >= 8 || (type != 2 && type != 3) || !ep->wMaxPacketSize || ep->wMaxPacketSize > 64) {
                    trace("layout_in_endpoint", number, ep->bEndpointAddress); goto cleanup;
                }
                readers[reader_count++] = (Reader){.endpoint = ep->bEndpointAddress,
                    .type = type, .interface = number, .size = ep->wMaxPacketSize};
            }
        }
    }
    if (!voice_in || !voice_out) { trace("layout_voice_pipes", voice_in, voice_out); goto cleanup; }
    for (int number = 0; number < 5; ++number)
        if (!seen[number]) { trace("layout_interface_missing", number, rc); goto cleanup; }
    operation = "capture receiver";
    /* macOS captures the entire device once, including all HID interfaces.
     * If the device was just recovered from unconfigured state, no kernel driver
     * may be attached yet (LIBUSB_ERROR_NOT_FOUND); treat that as already detached. */
    rc = libusb_detach_kernel_driver(handle, 3);
    if (rc == 0) {
        detached = 1;
    } else if (rc == LIBUSB_ERROR_NOT_FOUND) {
        rc = 0;
    } else {
        goto cleanup;
    }
    for (int number = 0; number < 5; ++number) {
        if (stopping || getppid() != parent) { rc = 0; goto cleanup; }
        snprintf(claim_operation, sizeof claim_operation, "claim interface %d", number);
        operation = claim_operation;
        rc = libusb_claim_interface(handle, number);
        if (rc) goto cleanup;
        claimed[number] = 1;
        if (!report_lengths[number]) { trace("descriptor_none", number, 0); continue; }
        unsigned char descriptor[1024];
        snprintf(descriptor_operation, sizeof descriptor_operation,
                 "read HID descriptor interface %d length %d", number, report_lengths[number]);
        operation = descriptor_operation;
        /* Right after capture the receiver (behind a dock's USB 2 hub) often answers EP0 late or
         * stops mid-transfer; the kernel's own 5 s enumeration reads time out on it too. Giving up
         * hands it back, which re-enumerates it (15-25 s) and the next attempt meets the same
         * state (2026-11-27 23:24: four rounds, 2.5 min). Ask again while still holding it. */
        int best_rc = LIBUSB_ERROR_IO;
        for (int attempt = 0; attempt < DESCRIPTOR_ATTEMPTS; ++attempt) {
            if (attempt) usleep(DESCRIPTOR_RETRY_PAUSE_US);
            rc = libusb_control_transfer(handle, 0x81, 6, 0x2200, number, descriptor,
                                         (uint16_t)report_lengths[number], DESCRIPTOR_TIMEOUT_MS);
            best_rc = rc;
            if (rc == report_lengths[number] || rc == LIBUSB_ERROR_NO_DEVICE) break;
            trace("descriptor_attempt_failed", number, rc);
        }
        if (best_rc == LIBUSB_ERROR_NO_DEVICE) { rc = best_rc; goto cleanup; }
        if (best_rc > 0) {
            if (best_rc != report_lengths[number]) trace("descriptor_short", number, best_rc);
            descriptor_ok[number] = 1;
            if (number != 3) ++key_descriptors_ok;
            packet("descriptor", number, descriptor, best_rc);
        } else {
            /* Do not abort the entire 5-interface session when one interface (e.g. interface 0
             * on an XFDA400_B batch behind a USB 2.0 hub) fails EP0 report-descriptor read:
             * keep going so the remaining key and voice interfaces stay usable. */
            trace("descriptor_skipped", number, best_rc);
            last_desc_err = best_rc ? best_rc : LIBUSB_ERROR_IO;
            last_desc_iface = number;
        }
    }
    if (key_descriptors_ok == 0) {
        snprintf(descriptor_operation, sizeof descriptor_operation,
                 "read HID descriptor interface %d length %d",
                 last_desc_iface, report_lengths[last_desc_iface]);
        operation = descriptor_operation;
        rc = last_desc_err;
        goto cleanup;
    }
    operation = "start continuous reads";
    for (int i = 0; i < reader_count; ++i) {
        Reader *r = &readers[i];
        if (r->interface != 3 && !descriptor_ok[r->interface]) continue;
        r->transfer = libusb_alloc_transfer(0);
        if (!r->transfer) { rc = LIBUSB_ERROR_NO_MEM; goto cleanup; }
        if (r->type == 3)
            libusb_fill_interrupt_transfer(r->transfer, handle, r->endpoint, r->buffer, r->size, received, r, 0);
        else
            libusb_fill_bulk_transfer(r->transfer, handle, r->endpoint, r->buffer, r->size, received, r, 0);
        rc = submit_reader(r);
        if (rc) goto cleanup;
    }
    double base_idle_sync_s = is_pid_0601 ? IDLE_SYNC_0601_SECONDS : IDLE_SYNC_SECONDS;
    double release_gap_s = is_pid_0601 ? VOICE_0601_RELEASE_GAP_S : VOICE_RELEASE_GAP_S;
    operation = "initial voice sync";
    rc = is_pid_0601 ? command(handle, 7, 5, 0) : command(handle, 8, 1, 0);
    if (rc) goto cleanup;
    trace("collector_ready_sync", 0, 0);
    idle_sync = clock_now() + base_idle_sync_s;
    printf("{\"type\":\"ready\",\"interfaces\":%d,\"audio\":true,\"product\":%u}\n", key_descriptors_ok, (unsigned)open_pid);
    while (!stopping && getppid() == parent) {
        char controls[64];
        ssize_t length = read(STDIN_FILENO, controls, sizeof controls);
        if (!length) break;
        for (ssize_t i = 0; i < length; ++i) {
            operation = "voice command";
            if (controls[i] == 'S' && phase == 0) {
                trace("control_start", phase, 0);
                rc = command(handle, 0x82, 1, 0);
                if (!rc) rc = is_pid_0601 ? command(handle, 1, 1, 0) : command(handle, 8, 1, 0);
                if (rc) goto cleanup;
                phase = is_pid_0601 ? 2 : 1; deadline = clock_now() + 8;
                session_start = 0; last_audio = 0; implicit_stream = 0; ignored_audio_logged = 0;
            } else if (controls[i] == 'T' && phase) {
                trace("control_stop", phase, 0);
                if (phase != 4) {
                    rc = command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS);
                    if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                    if (rc) { trace("voice_stop_failed", phase, rc); rc = 0; }
                }
                session_start = 0; last_audio = 0; implicit_stream = 0;
                if (phase == 3) { phase = 4; deadline = clock_now() + 0.06; }
                else { phase = 0; idle_sync = clock_now() + base_idle_sync_s; puts("{\"type\":\"end\"}"); }
            } else if (controls[i] == 'X') { stopping = 1; break; }
        }
        if (stopping) break;
        struct timeval wait = {0, 20000};
        operation = "wait for receiver";
        rc = libusb_handle_events_timeout(context, &wait);
        if (rc == LIBUSB_ERROR_INTERRUPTED) { rc = 0; continue; }
        if (rc) goto cleanup;
        for (int i = 0; i < reader_count; ++i) {
            Reader *r = &readers[i];
            if (!r->completed) continue;
            unsigned char bytes[64];
            int transferred = r->transfer->actual_length;
            operation = "read receiver";
            enum libusb_transfer_status status = r->transfer->status;
            if (!stopping && (status == LIBUSB_TRANSFER_ERROR || status == LIBUSB_TRANSFER_CANCELLED)) {
                double now = clock_now();
                if (now < r->retry_after) { rc = 0; continue; }
                r->retry_after = now + 0.1;
                trace("read_retry", phase, status);
                rc = submit_reader(r);
                if (!rc) { r->io_errors = 0; rc = 0; continue; }
                if (r->io_errors < 5 && rc != LIBUSB_ERROR_NO_DEVICE && rc != LIBUSB_ERROR_OTHER) {
                    ++r->io_errors;
                    if (rc == LIBUSB_ERROR_PIPE || rc == LIBUSB_ERROR_IO) {
                        trace("read_retry_clear_halt", phase, r->endpoint);
                        (void)libusb_clear_halt(handle, r->endpoint);
                        usleep(20000);
                        rc = submit_reader(r);
                        if (!rc) { r->io_errors = 0; rc = 0; continue; }
                    }
                    if (rc != LIBUSB_ERROR_NO_DEVICE && rc != LIBUSB_ERROR_OTHER) {
                        trace("read_retry_deferred", phase, rc);
                        r->retry_after = clock_now() + 0.2;
                        r->completed = 1;
                        rc = 0;
                        continue;
                    }
                }
            }
            /* Right after the host confirmed a re-linked remote (05 00 01 01) one endpoint
             * stalled and the session ended (2026-11-27 19:46:52). A stall is the device asking
             * for its halt to be cleared; do that and keep reading, a few times in a row at most. */
            if (!stopping && status == LIBUSB_TRANSFER_STALL && r->stalls < 3) {
                ++r->stalls;
                trace("read_stall", phase, r->endpoint);
                rc = libusb_clear_halt(handle, r->endpoint);
                if (!rc) rc = submit_reader(r);
                if (!rc) continue;
                goto cleanup;
            }
            rc = transfer_error(status);
            if (rc) goto cleanup;
            r->retry_after = 0;
            r->stalls = 0;
            r->io_errors = 0;
            if (transferred < 0 || transferred > r->size) { rc = LIBUSB_ERROR_IO; goto cleanup; }
            memcpy(bytes, r->buffer, (size_t)transferred);
            rc = submit_reader(r);
            if (rc) goto cleanup;
            if (!transferred) continue;
            if (r->interface != 3) { packet("report", r->interface, bytes, transferred); continue; }
            operation = "voice handshake";
            if (transferred >= 2 && bytes[0] == 1 && bytes[1] != 0x81) {
                memset(bytes + transferred, 0, (size_t)(64 - transferred));
                trace_bytes("voice_packet", phase, bytes);
            }
            /* A remote (re)linking to the receiver announces itself (01 86 01 0c + its id) and
             * stays unconfirmed until the host answers 05 00 01 01: the set-top box sends exactly
             * that 1.8 ms later (盒子USB抓包原始数据.txt:4177), and the voice key then arrives as
             * 01 82 03. Unanswered, or answered with a voice handshake, the remote kept its LED
             * on and no key or voice reached the host (2026-11-27 12:45 and 19:18). */
            /* The receiver's own voice key report (press byte 6 = 1, release = 0). Batch XFDA400_B
             * sends no HID code for the key, so the app merges this with `hid:7:62` itself. */
            if (!is_pid_0601 && transferred >= 3 && bytes[0] == 1 && bytes[1] == 0x82 && (bytes[2] & 0x0f) == 3)
                printf("{\"type\":\"voice_key\",\"down\":%s}\n",
                       transferred >= 7 && bytes[6] == 0 ? "false" : "true");
            if (!is_pid_0601 && transferred >= 3 && bytes[0] == 1 && bytes[1] == 0x86 && bytes[2]) {
                trace("remote_announce", phase, bytes[3]);
                rc = send_frame(handle, 5, 0, 1, 1, 1);
                if (rc) goto cleanup;
            } else if (is_pid_0601 && transferred >= 7 && bytes[0] == 1 && bytes[1] == 0x82
                       && (bytes[2] & 0x0f) == 3 && bytes[6] == 0) {
                trace("vendor_release_0601", phase, 0);
                rc = command_timeout(handle, 0x82, 1, 0, VOICE_STOP_TIMEOUT_MS);
                if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                if (rc) { trace("voice_ack_failed", phase, rc); rc = 0; }
                if (phase && phase != 4) {
                    rc = command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS);
                    if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                    if (rc) { trace("voice_stop_failed", phase, rc); rc = 0; }
                    session_start = 0; last_audio = 0; implicit_stream = 0;
                    if (phase == 3) { phase = 4; deadline = clock_now() + 0.06; }
                    else { phase = 0; idle_sync = clock_now() + base_idle_sync_s; puts("{\"type\":\"end\"}"); }
                }
            } else if (phase == 0 && transferred >= 3 && bytes[0] == 1 && bytes[1] == 0x82
                       && (bytes[2] & 0x0f) == 3 && !(transferred >= 7 && bytes[6] == 0)) {
                trace("vendor_request", phase, 0);
                rc = command(handle, 0x82, 1, 0);
                if (!rc) rc = is_pid_0601 ? command(handle, 1, 1, 0) : command(handle, 8, 1, 0);
                if (rc) goto cleanup;
                phase = is_pid_0601 ? 2 : 1; deadline = clock_now() + 8;
                session_start = 0; last_audio = 0; implicit_stream = 0; ignored_audio_logged = 0;
            } else if (!is_pid_0601 && phase != 0 && transferred >= 3 && bytes[0] == 1 && bytes[1] == 0x82
                       && (bytes[2] & 0x0f) == 3 && !(transferred >= 7 && bytes[6] == 0)) {
                /* XFDA400_B firmware re-enumerates (USB reset) ~0.87 s after an unacknowledged
                 * 01 82 03 ... 01 00 78 packet (e.g. button bounce or rapid re-press while phase!=0).
                 * ACK it immediately with 01 82 01 00 so the receiver does not drop off USB. */
                trace("vendor_request_ack_busy", phase, 0);
                rc = command_timeout(handle, 0x82, 1, 0, VOICE_STOP_TIMEOUT_MS);
                if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                if (rc) { trace("vendor_request_ack_failed", phase, rc); rc = 0; }
            } else if (phase == 1 && transferred >= 4 && !memcmp(bytes, "\x01\x08\x01\x00", 4)) {
                rc = command(handle, 1, 1, 0);
                if (rc) goto cleanup;
                phase = 2;
            } else if (is_pid_0601 && is_0601_audio_end(bytes, transferred)) {
                trace("voice_0601_end", phase, 0);
                int was_active = phase != 0;
                phase = 0; session_start = 0; last_audio = 0; implicit_stream = 0;
                idle_sync = clock_now() + base_idle_sync_s;
                if (was_active) puts("{\"type\":\"end\"}");
            } else if ((phase == 1 || phase == 2) && transferred == 64
                       && bytes[0] == 1 && bytes[1] == 0x81) {
                /* Receiver batch XFDA400_B never acknowledges `01 08 01 00` so audio starts
                 * ~30-40 ms after the host's request. However, live alpha.59 capture.log proved
                 * XFDA400_B DOES acknowledge `01 01 xx 00` (54/54 echoes on `01 01 00 00`) and
                 * caps unconfirmed streams at ~55 frames (~0.75 s) unless `01 01 01 00` and
                 * immediate `01 0a 54 45` keepalive are sent when streaming opens. */
                int filler = !is_pid_0601 && is_audio_filler(bytes);
                double now_audio = clock_now();
                trace("audio_started_implicit", phase, filler ? -1 : bytes[46]);
                if (phase == 1) {
                    rc = command_timeout(handle, 1, 1, 0, VOICE_KEEPALIVE_TIMEOUT_MS);
                    if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                    if (rc) { trace("voice_start_ack_failed", phase, rc); rc = 0; }
                }
                phase = 3; deadline = now_audio + 60;
                session_start = now_audio;
                last_audio = filler ? 0 : now_audio;
                implicit_stream = !is_pid_0601;
                keepalive = is_pid_0601 ? now_audio + IDLE_SYNC_0601_SECONDS : 0;
                puts("{\"type\":\"start\"}");
                if (!filler) packet("audio", 3, bytes, transferred);
            } else if (phase == 2 && transferred >= 4 && !memcmp(bytes, "\x01\x01\x01\x00", 4)) {
                double now_audio = clock_now();
                trace("audio_started", phase, 0);
                phase = 3; deadline = now_audio + 60;
                keepalive = is_pid_0601 ? now_audio + IDLE_SYNC_0601_SECONDS : 0;
                session_start = now_audio; last_audio = 0; implicit_stream = 0;
                puts("{\"type\":\"start\"}");
            } else if (transferred >= 3 && bytes[0] == 1 && bytes[1] == 0x86) {
                trace("voice_state", phase, bytes[2]);
                if (!bytes[2] && phase && phase != 4) {
                    trace("voice_remote_end", phase, bytes[3]);
                    rc = command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS);
                    if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                    if (rc) { trace("voice_stop_failed", phase, rc); rc = 0; }
                    session_start = 0; last_audio = 0; implicit_stream = 0;
                    if (phase == 3) { phase = 4; deadline = clock_now() + 0.06; }
                    else { phase = 0; idle_sync = clock_now() + base_idle_sync_s; puts("{\"type\":\"end\"}"); }
                }
            } else if ((phase == 3 || phase == 4) && transferred >= 2 && bytes[0] == 1 && bytes[1] == 0x81) {
                if (transferred != 64) { trace("audio_short_drop", phase, transferred); continue; }
                if (is_pid_0601 || !is_audio_filler(bytes)) {
                    if (phase == 3) {
                        if (!last_audio) trace("audio_first", phase, bytes[46]);
                        last_audio = clock_now();
                    }
                    packet("audio", 3, bytes, transferred);
                }
            } else if (transferred >= 2 && bytes[0] == 1 && bytes[1] == 0x81
                       && (phase != 0 || (transferred == 64 && (is_pid_0601 || !is_audio_filler(bytes))))) {
                if (!ignored_audio_logged) {
                    trace("audio_ignored", phase, transferred);
                    ignored_audio_logged = 1;
                }
            }
        }
        double now = clock_now();
        if (phase == 0 && now >= idle_sync) {
            operation = "idle sync";
            rc = is_pid_0601 ? send_command(handle, 7, 5, 0, 0) : send_command(handle, 8, 1, 0, 0);
            if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
            /* A receiver that stops answering gets the sync ever more rarely (10 s doubling to
             * 5 min): every timed-out transfer is aborted by the host controller, and repeating
             * that against an unresponsive device drove a controller into errors that ended in a
             * kernel panic. Keys and voice still work the moment it answers again. */
            double interval = base_idle_sync_s;
            if (rc) {
                if (idle_failures < 5) ++idle_failures;
                for (int i = 0; i < idle_failures; ++i) interval *= 2;
                if (interval > 300) interval = 300;
                trace("idle_sync_failed", phase, rc);
                trace("idle_sync_backoff_s", phase, (int)interval);
            } else {
                idle_failures = 0;
            }
            rc = 0;
            idle_sync = now + interval;
        }
        operation = "voice keepalive";
        if (phase == 3 && now >= keepalive) {
            if (is_pid_0601) {
                rc = command_timeout(handle, 7, 5, 0, VOICE_KEEPALIVE_TIMEOUT_MS);
                if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                if (rc) { trace("voice_keepalive_failed", phase, rc); rc = 0; }
                keepalive = now + IDLE_SYNC_0601_SECONDS;
            } else {
                unsigned int ka_timeout = VOICE_KEEPALIVE_TIMEOUT_MS;
                rc = command_timeout(handle, 10, 84, 69, ka_timeout);
                if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                if (rc) {
                    trace("voice_keepalive_failed", phase, rc);
                    rc = 0;
                    keepalive = implicit_stream ? deadline + 1 : now + 1;
                } else {
                    keepalive = now + 1;
                }
            }
        }
        if (phase == 3 && last_audio == 0 && session_start > 0 && now - session_start > VOICE_NO_AUDIO_TIMEOUT_S) {
            operation = "voice stop";
            trace("voice_no_audio_timeout", phase, 0);
            rc = command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS);
            if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
            if (rc) { trace("voice_stop_failed", phase, rc); rc = 0; }
            phase = 0; session_start = 0; last_audio = 0; implicit_stream = 0;
            idle_sync = now + base_idle_sync_s;
            puts("{\"type\":\"end\"}");
        } else if (phase == 3 && last_audio > 0 && now - last_audio > release_gap_s) {
            /* XFDA400_B ends a session by stopping the audio stream without sending `01 86 00`,
             * so a 450 ms gap after the last non-filler frame ends the take (matches protocols.rs).
             * 0416:0601 uses a 3 s fallback gap in addition to explicit release / 01 81 00 FF. */
            operation = "voice stop";
            int audio_span_ms = session_start > 0 ? (int)((last_audio - session_start) * 1000.0) : 0;
            trace("voice_released", phase, audio_span_ms);
            rc = command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS);
            if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
            if (rc) { trace("voice_stop_failed", phase, rc); rc = 0; }
            phase = 0; session_start = 0; last_audio = 0; implicit_stream = 0;
            idle_sync = now + base_idle_sync_s;
            puts("{\"type\":\"end\"}");
        }
        if (phase && now >= deadline) {
            if (phase != 4) {
                operation = "voice stop";
                trace("voice_timeout", phase, 0);
                rc = command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS);
                if (rc == LIBUSB_ERROR_NO_DEVICE) goto cleanup;
                if (rc) { trace("voice_stop_failed", phase, rc); rc = 0; }
            }
            if (phase < 3) puts("{\"type\":\"warning\",\"message\":\"voice handshake timeout\"}");
            phase = 0; session_start = 0; last_audio = 0; implicit_stream = 0;
            idle_sync = now + base_idle_sync_s;
            puts("{\"type\":\"end\"}");
        }
        if (ferror(stdout)) break;
    }
cleanup:
    trace("collector_exit", phase, rc);
    if (rc) error(operation, rc);
    if (handle && phase) {
        command_timeout(handle, 1, 0, 0, VOICE_STOP_TIMEOUT_MS); puts("{\"type\":\"end\"}");
    }
    stop_readers(context, readers, reader_count);
    for (int number = 4; number >= 0; --number)
        if (claimed[number]) libusb_release_interface(handle, number);
    if (detached) {
        int restored = libusb_attach_kernel_driver(handle, 3);
        if (restored) { error("restore drivers; unplug receiver", restored); rc = restored; }
    }
    if (config) libusb_free_config_descriptor(config);
    if (handle) libusb_close(handle);
    libusb_exit(context);
    return rc ? 1 : 0;
}
