/* Deterministic USB fixture for v1 native/Capture.c (ported from v0.3.1 desktop/native/tests).
 * No link to libusb, root, launchd or real hardware.
 * Build: clang -std=c11 -I"$(brew --prefix libusb)/include/libusb-1.0" capture_test.c -o /tmp/capture_test
 * Run:   for s in 0 1 2 3 4 5 6 7 8 9 10 11 12 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do /tmp/capture_test $s || echo FAIL $s; done */
#include <libusb.h>
#include <assert.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
static int scenario, stage, reads, detached, restored, claims, releases, stops, audio, key_reports, remote_ended;
static int descriptor_reads;
static int ready_syncs, vendor_sent, idle_attempts, announced, announce_acks, handshake_before_ack, halts_cleared, stalled;
static int xfda_filler_sent, xfda_release_sent, xfda_late_filler_sent, keepalive_attempts, vendor_requests_out, start_acks_out;
static int hb_0601_out, xfrb_end_sent, xfrb_ack_sent, bounce_vendor_sent, deferred_submits;
static double ticks;
static struct libusb_transfer *pending_transfers[16];
static int cancel_requested[16], allocations, freed, submitted, cancelled;
static uid_t fixture_uid(void) { return 0; }
static pid_t fixture_parent(void) { return reads > (scenario >= 24 ? 30 : 15) ? 1 : 42; }
static int fixture_fcntl(int fd, int cmd, ...) { (void)fd; (void)cmd; return 0; }
static int fixture_clock(clockid_t kind, struct timespec *t) {
    (void)kind;
    double step = 0.02;
    if (scenario == 20 && reads <= 15) step = 20;
    else if (scenario == 7) step = 0.3;
    else if (scenario == 18 && stage == 3) step = 61;
    else if ((scenario == 24 || scenario == 28) && audio >= 3) step = 0.2;
    else if (scenario == 25 && stage >= 1) step = audio < 5 ? 0.22 : 0.2;
    else if (scenario == 26 && stage == 3 && audio == 0) step = 0.35;
    else if (scenario == 31) step = 0.15;
    ticks += step;
    t->tv_sec = (time_t)ticks; t->tv_nsec = (long)((ticks - t->tv_sec)*1e9); return 0;
}
static ssize_t fixture_read(int fd, void *buffer, size_t size) {
    (void)fd; (void)size; reads++;
    if (reads == 1 && scenario != 14 && scenario != 15 && scenario != 19 && scenario != 20 && scenario != 21
        && scenario != 24 && scenario != 25 && scenario != 27 && scenario != 28 && scenario != 31) {
        *(char *)buffer = 'S'; return 1;
    }
    if ((scenario == 3 || scenario == 15) && reads == 2) { *(char *)buffer = 'T'; return 1; }
    if (audio && reads == 5 && scenario < 16) { *(char *)buffer = 'T'; return 1; }
    if (scenario == 26 && audio >= 2 && reads == 10) { *(char *)buffer = 'T'; return 1; }
    return -1;
}
#define main collector_main
#define geteuid fixture_uid
#define getppid fixture_parent
#define fcntl fixture_fcntl
#define clock_gettime fixture_clock
#define read fixture_read
#include "../Capture.c"
#undef main
#undef read
#undef fcntl
#undef getppid
#undef geteuid
#undef clock_gettime

static unsigned char hid_descriptor[9] = {9, 0x21, 0x11, 1, 0, 1, 0x22, 2, 0};
static struct libusb_endpoint_descriptor endpoints[6];
static struct libusb_interface_descriptor interfaces[5];
static struct libusb_interface groups[5];
static struct libusb_config_descriptor configuration;
int libusb_init(libusb_context **ctx) { *ctx = (void *)1; return 0; }
void libusb_exit(libusb_context *ctx) { (void)ctx; }
libusb_device_handle *libusb_open_device_with_vid_pid(libusb_context *ctx, uint16_t v, uint16_t p) {
    (void)ctx;
    if (scenario == 27) {
        if (v == 0x0416 && p == 0x0602) return NULL;
        assert(v == 0x0416 && p == 0x0601);
        return (void *)2;
    }
    assert(v == 0x0416 && p == 0x0602); return (void *)2;
}
libusb_device *libusb_get_device(libusb_device_handle *h) { (void)h; return (void *)3; }
void libusb_close(libusb_device_handle *h) { (void)h; }
int libusb_get_active_config_descriptor(libusb_device *d, struct libusb_config_descriptor **out) {
    (void)d;
    if (scenario == 4) hid_descriptor[7] = 0; // reject zero report length before capture
    for (int i = 0; i < 5; ++i) {
        int is_xfda = (scenario == 24 || scenario == 25 || scenario == 27 || scenario == 28);
        endpoints[i].bEndpointAddress = i == 3 ? (is_xfda ? 0x82 : 0x84)
            : (is_xfda && i == 1) ? 0x85 : (0x81 + i);
        endpoints[i].bmAttributes = 3; endpoints[i].wMaxPacketSize = i == 3 ? 64 : 8;
        interfaces[i].bInterfaceNumber = i; interfaces[i].bInterfaceClass = 3;
        interfaces[i].extra = hid_descriptor; interfaces[i].extra_length = sizeof hid_descriptor;
        interfaces[i].bNumEndpoints = 1; interfaces[i].endpoint = &endpoints[i];
        groups[i].num_altsetting = 1; groups[i].altsetting = &interfaces[i];
    }
    // Voice IN + OUT must be contiguous.
    endpoints[5] = endpoints[4]; interfaces[4].endpoint = &endpoints[5];
    if (scenario == 27) {
        endpoints[4].bEndpointAddress = 0x03; endpoints[4].bmAttributes = 2; endpoints[4].wMaxPacketSize = 64;
    } else if (scenario == 24 || scenario == 25 || scenario == 28) {
        endpoints[4].bEndpointAddress = 0x03; endpoints[4].bmAttributes = 3; endpoints[4].wMaxPacketSize = 64;
    } else {
        endpoints[4].bEndpointAddress = 0x05; endpoints[4].bmAttributes = 2; endpoints[4].wMaxPacketSize = 64;
    }
    interfaces[3].bNumEndpoints = 2;
    // Scenario 29: XFDA400_B unit whose interfaces 0 and 2 have no endpoints and no HID descriptor (Issue #26).
    // Scenario 30: an interface WITH an IN pipe but no HID descriptor is still rejected before capture.
    if (scenario == 29) for (int i = 0; i <= 2; i += 2) { interfaces[i].bNumEndpoints = 0; interfaces[i].extra_length = 0; }
    if (scenario == 30) interfaces[1].extra_length = 0;
    configuration.bNumInterfaces = scenario == 1 ? 4 : 5; configuration.interface = groups;
    *out = &configuration; return 0;
}
void libusb_free_config_descriptor(struct libusb_config_descriptor *c) { (void)c; }
int libusb_detach_kernel_driver(libusb_device_handle *h, int n) { (void)h; assert(n == 3); detached++; return 0; }
int libusb_attach_kernel_driver(libusb_device_handle *h, int n) { (void)h; assert(n == 3); restored++; return 0; }
int libusb_claim_interface(libusb_device_handle *h, int n) {
    (void)h; if (scenario == 2 && n == 2) return LIBUSB_ERROR_ACCESS; claims++; return 0;
}
int libusb_release_interface(libusb_device_handle *h, int n) {
    (void)h; (void)n;
    for (int i = 0; i < 16; ++i) assert(!pending_transfers[i]);
    releases++; return 0;
}
int libusb_control_transfer(libusb_device_handle *h, uint8_t type, uint8_t request,
                           uint16_t value, uint16_t index, unsigned char *data, uint16_t len, unsigned int timeout) {
    (void)h; (void)index; (void)timeout; assert(type == 0x81 && request == 6 && value == 0x2200 && len >= 2);
    if (len != 2) return LIBUSB_ERROR_PIPE; // hardware rejects oversized report requests
    descriptor_reads++;
    if (scenario == 5) return 1; // never publish a truncated descriptor as ready
    // Scenario 22: the receiver times out twice right after capture, then answers.
    if (scenario == 22 && index == 0 && descriptor_reads <= 2) return LIBUSB_ERROR_TIMEOUT;
    // Scenario 23: the receiver never answers.
    if (scenario == 23) return LIBUSB_ERROR_TIMEOUT;
    data[0] = 5; data[1] = 7; return 2;
}
static int handle_voice_out(unsigned char ep, unsigned char *data, int len, int *count) {
    assert((ep == 5 || ep == 3) && len == 64);
    // Scenario 20: the receiver answers the ready sync, then every idle sync times out.
    if (scenario == 20 && data[1] == 8 && stage) { idle_attempts++; *count = 0; return LIBUSB_ERROR_TIMEOUT; }
    // Scenario 25: XFDA400_B keepalive and stop commands time out on interrupt OUT 0x03.
    if (scenario == 25 && data[1] == 10) { keepalive_attempts++; *count = 0; return LIBUSB_ERROR_TIMEOUT; }
    if (scenario == 25 && data[1] == 1 && !data[2]) { stage = 0; stops++; *count = 0; return LIBUSB_ERROR_TIMEOUT; }
    if (data[0] == 5) { assert(data[1] == 0 && data[2] == 1 && data[3] == 1); announce_acks++; *count = 64; return 0; }
    if (announced && !announce_acks && data[1] == 0x82) handshake_before_ack = 1;
    if (data[1] == 0x82 && data[2] == 1) vendor_requests_out++;
    if (data[1] == 7 && data[2] == 5) { if (!stage && !hb_0601_out) ready_syncs++; hb_0601_out++; }
    if (data[1] == 10) keepalive_attempts++;
    if (data[1] == 8) { assert(scenario != 27); if (!stage) ready_syncs++; stage = 1; }
    if (data[1] == 1 && data[2]) { start_acks_out++; stage = 2; }
    if (data[1] == 1 && !data[2]) { stage = 0; stops++; }
    *count = 64; return 0;
}
int libusb_bulk_transfer(libusb_device_handle *h, unsigned char ep, unsigned char *data, int len, int *count, unsigned int timeout) {
    (void)h; (void)timeout; assert(ep == 5 || (scenario == 27 && ep == 3));
    return handle_voice_out(ep, data, len, count);
}
int libusb_interrupt_transfer(libusb_device_handle *h, unsigned char ep, unsigned char *data, int len, int *count, unsigned int timeout) {
    (void)h; (void)timeout; assert(ep == 3);
    return handle_voice_out(ep, data, len, count);
}
struct libusb_transfer *libusb_alloc_transfer(int packets) {
    assert(packets == 0); allocations++;
    return calloc(1, sizeof(struct libusb_transfer));
}
void libusb_free_transfer(struct libusb_transfer *transfer) {
    for (int i = 0; i < 16; ++i) assert(pending_transfers[i] != transfer);
    freed++; free(transfer);
}
int libusb_submit_transfer(struct libusb_transfer *transfer) {
    assert(transfer->timeout == 0); // no periodic pipe cancellation while holding a key
    submitted++;
    if ((scenario == 8 && submitted == 3) || (scenario == 10 && submitted == 6)) return LIBUSB_ERROR_IO;
    // Scenario 31 (Audit P1-5): initial retry of ep 0x81 after LIBUSB_TRANSFER_ERROR fails with
    // LIBUSB_ERROR_BUSY, forcing `read_retry_deferred`; next attempt after retry_after succeeds.
    if (scenario == 31 && transfer->endpoint == 0x81 && deferred_submits < 1 && submitted > 5) {
        deferred_submits++;
        return LIBUSB_ERROR_BUSY;
    }
    for (int i = 0; i < 16; ++i) {
        assert(pending_transfers[i] != transfer);
    }
    for (int i = 0; i < 16; ++i) if (!pending_transfers[i]) {
        pending_transfers[i] = transfer; cancel_requested[i] = 0; return 0;
    }
    assert(0); return LIBUSB_ERROR_NO_MEM;
}
int libusb_clear_halt(libusb_device_handle *h, unsigned char ep) { (void)h; assert(ep & 0x80); halts_cleared++; return 0; }
int libusb_cancel_transfer(struct libusb_transfer *transfer) {
    for (int i = 0; i < 16; ++i) if (pending_transfers[i] == transfer) {
        cancel_requested[i] = 1; cancelled++; return 0;
    }
    return LIBUSB_ERROR_NOT_FOUND;
}
int libusb_handle_events_timeout(libusb_context *ctx, struct timeval *wait) {
    (void)ctx; assert(wait->tv_sec == 0 && wait->tv_usec <= 20000);
    int pending_count = 0;
    for (int i = 0; i < 16; ++i) pending_count += pending_transfers[i] != NULL;
    // One completed read may await re-arming; scenario 29 has only 3 readers (IF0/IF2 are empty).
    if (!cancelled) assert(pending_count >= (scenario == 29 ? 2 : 4));
    for (int i = 0; i < 16; ++i) {
        struct libusb_transfer *t = pending_transfers[i];
        if (!t) continue;
        unsigned char *data = t->buffer;
        int length = 0;
        t->status = LIBUSB_TRANSFER_COMPLETED;
        if (cancel_requested[i]) t->status = LIBUSB_TRANSFER_CANCELLED;
        else if (scenario == 12 && t->endpoint == 0x81) t->status = LIBUSB_TRANSFER_ERROR;
        // Scenario 21: right after the remote was confirmed, the key endpoint stalls once.
        else if (scenario == 21 && t->endpoint == 0x81 && announce_acks && !stalled) { t->status = LIBUSB_TRANSFER_STALL; stalled = 1; }
        else if (scenario == 21 && t->endpoint == 0x81 && stalled == 1) {
            memset(data, 0, 8); data[2] = 30; length = 8; stalled = 2; key_reports++;
        }
        else if (scenario == 11 && t->endpoint == 0x81 && key_reports < 2) {
            t->status = LIBUSB_TRANSFER_ERROR; key_reports++;
        }
        else if (scenario == 31 && t->endpoint == 0x81 && !deferred_submits && key_reports == 0) {
            t->status = LIBUSB_TRANSFER_ERROR;
        }
        else if (scenario == 31 && t->endpoint == 0x81 && deferred_submits >= 1 && key_reports == 0) {
            memset(data, 0, 8); data[2] = 30; length = 8; key_reports++;
        }
        else if (scenario == 9 && t->endpoint == 0x81) t->status = LIBUSB_TRANSFER_NO_DEVICE;
        else if ((scenario == 6 || scenario == 10) && t->endpoint == 0x81 && key_reports < 4) {
            memset(data, 0, 8); length = 8;
            if (key_reports % 2 == 0) data[2] = 30;
            key_reports++;
            if (key_reports == 2) t->status = LIBUSB_TRANSFER_TIMED_OUT;
        } else if (scenario == 7 && t->endpoint == 0x81 &&
                   (reads == 1 || reads == 12 || reads == 13 || reads == 14)) {
            memset(data, 0, 8); length = 8;
            if (reads == 1 || reads == 13) data[2] = 30;
        } else if ((scenario == 14 || (scenario == 15 && reads == 1)) && t->endpoint == 0x84 && !vendor_sent) {
            memset(data, 0, 64); data[0] = 1; data[1] = 0x82; data[2] = 3; length = 3; stage = 1; vendor_sent = 1;
        } else if ((scenario == 19 || scenario == 21) && t->endpoint == 0x84 && !announced) {
            // A remote re-linking announces itself (01 86 01 0c + id) while the app sent no 'S'.
            memset(data, 0, 64); data[0] = 1; data[1] = 0x86; data[2] = 1; data[3] = 0x0c; length = 16; announced = 1;
        } else if (scenario == 19 && t->endpoint == 0x84 && announce_acks && !vendor_sent) {
            // Once confirmed, the voice key arrives as 01 82 03 (box capture order).
            memset(data, 0, 64); data[0] = 1; data[1] = 0x82; data[2] = 3; length = 3; vendor_sent = 1;
        } else if ((scenario == 16 || scenario == 17 || scenario == 19) && t->endpoint == 0x84 && audio == 1 && !remote_ended) {
            memset(data, 0, 64); data[0] = 1; data[1] = 0x86; data[3] = 0x13; length = 4; remote_ended = 1;
        } else if ((scenario == 24 || scenario == 25 || scenario == 28) && t->endpoint == 0x82) {
            // XFDA400_B timeline: 01 82 03 ... 01 press -> NO 01 08 / 01 01 acks -> leading
            // 0xFFFFFFFF filler -> 3 real audio frames -> silence (>450 ms) -> trailing filler
            // + late 01 82 03 ... 00 release packet (which must NOT re-trigger a handshake).
            // Scenario 28 injects a bounced 01 82 03 ... 01 00 78 mid-take and verifies ACK.
            memset(data, 0, 64);
            if (!vendor_sent) {
                data[0] = 1; data[1] = 0x82; data[2] = 3; data[6] = 1; data[8] = 0x78;
                length = 64; vendor_sent = 1;
            } else if (stage >= 1 && !xfda_filler_sent) {
                data[0] = 1; data[1] = 0x81;
                memset(data + 3, 0xff, 61);
                length = 64; xfda_filler_sent = 1;
            } else if (scenario == 28 && stage >= 1 && audio == 1 && !bounce_vendor_sent) {
                data[0] = 1; data[1] = 0x82; data[2] = 3; data[6] = 1; data[8] = 0x78;
                length = 64; bounce_vendor_sent = 1;
            } else if (stage >= 1 && audio < (scenario == 25 ? 5 : 3)) {
                data[0] = 1; data[1] = 0x81; data[46] = (unsigned char)(212 + audio);
                length = 64; audio++;
            } else if (stage == 0 && audio == (scenario == 25 ? 5 : 3) && !xfda_late_filler_sent) {
                data[0] = 1; data[1] = 0x81;
                memset(data + 3, 0xff, 61);
                length = 64; xfda_late_filler_sent = 1;
            } else if (stage == 0 && xfda_late_filler_sent && !xfda_release_sent) {
                data[0] = 1; data[1] = 0x82; data[2] = 3; data[6] = 0;
                length = 64; xfda_release_sent = 1;
            } else continue;
        } else if (scenario == 27 && t->endpoint == 0x82) {
            // 0416:0601 (XFRB303): 01 82 03 [6]=1 -> host sends 01 82 01 + 01 01 01 (no 01 08) ->
            // dev acks 01 01 01 00 -> 3 audio frames -> 01 82 03 [6]=0 release -> host sends 01 82 01 + 01 01 00 ->
            // dev sends explicit end 01 81 00 FF.
            memset(data, 0, 64);
            if (!vendor_sent) {
                data[0] = 1; data[1] = 0x82; data[2] = 3; data[6] = 1;
                length = 64; vendor_sent = 1;
            } else if (stage == 2 && !xfrb_ack_sent) {
                data[0] = 1; data[1] = 1; data[2] = 1; data[3] = 0;
                length = 64; xfrb_ack_sent = 1; stage = 3;
            } else if (stage == 3 && audio < 3) {
                data[0] = 1; data[1] = 0x81; data[2] = 1;
                memset(data + 46, 0xff, 4); // must NOT be dropped as 0602 filler
                length = 64; audio++;
            } else if (stage == 3 && audio == 3 && !xfda_release_sent) {
                data[0] = 1; data[1] = 0x82; data[2] = 3; data[6] = 0;
                length = 64; xfda_release_sent = 1;
            } else if (xfda_release_sent && !xfrb_end_sent) {
                data[0] = 1; data[1] = 0x81; data[2] = 0; data[3] = 0xff;
                length = 64; xfrb_end_sent = 1;
            } else continue;
        } else if (scenario == 26 && t->endpoint == 0x84 && stage) {
            // XFDAG01_B normal handshake with 0.7 s delay before first audio (must NOT be killed
            // by the 0.45 s audio gap check while last_audio == 0).
            memset(data, 0, 64); data[0] = 1;
            if (stage == 1) { data[1] = 8; data[2] = 1; length = 4; }
            else if (stage == 2) { data[1] = 1; data[2] = 1; length = 4; stage = 3; }
            else if (reads < 6) continue;
            else { data[1] = 0x81; data[46] = (unsigned char)audio; length = 64; audio++; }
        } else if (t->endpoint == 0x84 && stage && !(scenario == 3 && stage == 1)) {
            memset(data, 0, 64); data[0] = 1;
            if (stage == 1) { data[1] = 8; data[2] = 1; length = 4; }
            else if (stage == 2) { data[1] = 1; data[2] = 1; length = 4; stage = 3; }
            else { data[1] = 0x81; length = 64; audio++; }
        } else continue; // a pending read stays armed when no bytes arrive
        t->actual_length = length;
        pending_transfers[i] = NULL;
        t->callback(t);
    }
    return 0;
}
const char *libusb_error_name(int code) { (void)code; return "fixture-error"; }
int main(int argc, char **argv) {
    scenario = argc > 1 ? atoi(argv[1]) : 0;
    int rc = collector_main(1, argv);
    if (scenario == 1 || scenario == 4 || scenario == 30) { assert(rc && !detached && !claims); }
    else if (scenario == 2) { assert(rc && claims == 2 && releases == 2 && restored == 1); }
    // Short non-empty HID descriptors are accepted (alpha.58); all-timeout still fails after all 5 interfaces.
    else if (scenario == 5) { assert(!rc && detached == 1 && claims == 5 && releases == 5 && restored == 1); }
    else if (scenario == 23) { assert(rc && claims == 5 && releases == 5 && restored == 1 && descriptor_reads == 5 * DESCRIPTOR_ATTEMPTS); }
    else if (scenario == 8 || scenario == 9 || scenario == 10) {
        assert(rc && claims == 5 && releases == 5 && restored == 1);
    }
    else { assert(!rc && detached == 1 && claims == 5 && releases == 5 && restored == 1 && (scenario == 11 || scenario == 20 || scenario == 21 || scenario == 31 || stops > 0)); }
    assert(freed == allocations);
    for (int i = 0; i < 16; ++i) assert(!pending_transfers[i]);
    if (scenario == 8) assert(cancelled == 2);
    if (scenario == 7) assert(cancelled == 5);
    if (scenario == 0) assert(audio > 0);
    if (scenario == 16 || scenario == 17) assert(audio == 1 && stops == 1);
    // Receiver-announced voice key: handshake without the app, then release ends the take.
    if (scenario == 19) assert(announce_acks == 1 && !handshake_before_ack && vendor_sent && audio == 1 && stops == 1 && remote_ended);
    if (scenario == 18) assert(!audio && stops == 1);
    if (scenario == 21) assert(announce_acks == 1 && halts_cleared == 1 && key_reports == 1);
    if (detached && claims == 5 && !rc) assert(ready_syncs == 1);
    if (scenario == 3) assert(!audio);
    // Late answers right after capture are asked again without handing the receiver back.
    if (scenario == 22) assert(detached == 1 && restored == 1 && descriptor_reads == 7 && ready_syncs == 1);
    // An unresponsive receiver is synced ever more rarely, not every 10 s (old: ~ticks / 10).
    if (scenario == 20) { fprintf(stderr, "idle attempts %d over %.0f s\n", idle_attempts, ticks); assert(idle_attempts >= 2 && idle_attempts * 30 < ticks); }
    // XFDA400_B implicit open sends `01 01 01 00` + immediate `01 0a 54 45`, then 450 ms release gap, trailing filler + late 01 82 03 ... 00 ignored.
    if (scenario == 24) assert(vendor_requests_out == 1 && start_acks_out == 1 && keepalive_attempts >= 1 && xfda_filler_sent == 1 && audio == 3 && stops == 1 && xfda_late_filler_sent == 1 && xfda_release_sent == 1);
    // XFDA400_B keepalive/stop timeout on OUT 0x03 never kills the 5-interface session (and backs off keepalive after 1 failure).
    if (scenario == 25) assert(!rc && vendor_requests_out == 1 && start_acks_out == 1 && keepalive_attempts == 1 && audio == 5 && stops == 1 && xfda_release_sent == 1);
    // XFDAG01_B normal handshake with delayed first audio (>0.45 s, <2.0 s) still streams.
    if (scenario == 26) assert(!rc && audio >= 2 && stops == 1);
    // 0416:0601 (XFRB303) full lifecycle: 01 07 05 00 sync, 01 82 03 press/release ACK, 01 01 01/00 without 01 08, 01 81 00 FF end.
    if (scenario == 27) assert(!rc && hb_0601_out >= 1 && vendor_requests_out == 2 && start_acks_out == 1 && audio == 3 && stops == 1 && xfrb_end_sent == 1);
    // XFDA400_B mid-take bounced 01 82 03 ... 01 00 78 must be ACKed with 01 82 01 00 without interrupting audio.
    if (scenario == 28) assert(!rc && bounce_vendor_sent == 1 && vendor_requests_out == 2 && start_acks_out == 1 && audio == 3 && stops == 1);
    if (scenario == 29) assert(!rc && claims == 5 && descriptor_reads == 3 && audio > 0);
    // Scenario 31 (Audit P1-5): deferred retry must keep r->completed = 1 so ep 0x81 re-arms and delivers keys.
    if (scenario == 31) assert(!rc && deferred_submits == 1 && key_reports == 1);
    return 0;
}
