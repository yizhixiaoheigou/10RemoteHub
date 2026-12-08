import { describe, expect, it } from "vitest";
import { computeCanvasLayout, LABEL_H, LABEL_ROW_H, splitSides } from "../canvasLayout";
import { setLanguagePref } from "../i18n";
import { calloutDetails, calloutMeta, keyLabel } from "../presentation";
import type { AppLayerData, ButtonData } from "../types";

function makeButton(id: string, name: string, rect: [number, number, number, number]): ButtonData {
  return {
    id,
    name,
    trigger: `hid:7:${id}`,
    rect,
    action: { kind: "none" },
    double_action: { kind: "none" },
    long_action: { kind: "none" },
  };
}

describe("RemoteCanvas elbow leader-line layout", () => {
  it("balances center-column buttons across left and right sides", () => {
    const buttons = [
      makeButton("c1", "上", [0.42, 0.2, 0.16, 0.06]),
      makeButton("c2", "确定", [0.42, 0.3, 0.16, 0.06]),
      makeButton("c3", "下", [0.42, 0.4, 0.16, 0.06]),
      makeButton("c4", "语音", [0.42, 0.5, 0.16, 0.06]),
      makeButton("c5", "主页", [0.42, 0.6, 0.16, 0.06]),
      makeButton("c6", "0", [0.42, 0.85, 0.16, 0.06]),
    ];
    const sides = splitSides(buttons);
    expect(Math.abs(sides[0].length - sides[1].length)).toBeLessThanOrEqual(1);
    expect(sides[0].length + sides[1].length).toBe(6);
  });

  it("keeps callout labels monotonic and non-overlapping even for 30 buttons", () => {
    const buttons: ButtonData[] = [];
    for (let row = 0; row < 10; row++) {
      const y = 0.06 + row * 0.088;
      buttons.push(makeButton(`l-${row}`, `左${row}`, [0.12, y, 0.2, 0.055]));
      buttons.push(makeButton(`m-${row}`, `中${row}`, [0.4, y, 0.2, 0.055]));
      buttons.push(makeButton(`r-${row}`, `右${row}`, [0.68, y, 0.2, 0.055]));
    }

    const layout = computeCanvasLayout(760, 660, 0.34, buttons, (b) => b.name);
    expect(layout.items).toHaveLength(30);

    for (const side of [0, 1] as const) {
      const sideItems = layout.items.filter((i) => i.side === side);
      expect(sideItems.length).toBeGreaterThanOrEqual(13);
      for (let i = 1; i < sideItems.length; i++) {
        // Strictly ordered top-to-bottom on both anchors and targets -> zero leader crossings
        expect(sideItems[i].target.y).toBeGreaterThan(sideItems[i - 1].target.y);
        expect(sideItems[i].labelRect.y).toBeGreaterThan(sideItems[i - 1].labelRect.y);
      }
      const last = sideItems[sideItems.length - 1];
      expect(last.labelRect.y + LABEL_H).toBeLessThanOrEqual(660);
    }

    // Inner-column keys routed to the same side as an outer key exit through the inter-row gutter
    // (strictly below the outer key's bottom edge) so they never slice across neighboring digits.
    const leftOuter = layout.items.find((i) => i.id === "l-0")!;
    const mid0 = layout.items.find((i) => i.id === "m-0")!;
    if (mid0.side === leftOuter.side) {
      expect(mid0.points.length).toBe(4);
      expect(mid0.elbow.y).toBeGreaterThan(leftOuter.hotspot.y + leftOuter.hotspot.height);
    }
  });
});

describe("OS-native presentation and AppLayer callout states", () => {
  it("formats macOS HIG glyphs and Windows/Linux text chords accurately", () => {
    expect(keyLabel(["cmd", "shift", "4"], "darwin")).toBe("⇧⌘4");
    expect(keyLabel(["alt"], "darwin")).toBe("⌥ Option");
    expect(keyLabel(["ctrl", "shift", "a"], "windows")).toBe("Ctrl + Shift + A");
    expect(keyLabel(["cmd", "e"], "windows")).toBe("Win + E");
  });

  it("marks blocked keys and AppLayer overrides accurately", () => {
    const commonMap = new Map([["copy", "复制"]]);
    const power = makeButton("tv-power", "电源", [0.1, 0.1, 0.2, 0.06]);
    expect(calloutMeta(power, null, commonMap, "darwin")).toEqual({
      text: "电源 · 不能设置",
      state: "blocked",
      overridden: false,
    });

    const ok = makeButton("btn-ok", "确定", [0.4, 0.4, 0.2, 0.08]);
    ok.action = { kind: "common", target: "copy" };
    const layer: AppLayerData = {
      id: "l1",
      app_id: "com.microsoft.VSCode",
      name: "VS Code",
      enabled: true,
      overrides: {
        "btn-ok": { single: { kind: "shortcut", keys: ["cmd", "s"] } },
      },
    };
    expect(calloutMeta(ok, layer, commonMap, "darwin")).toEqual({
      text: "★ 确定  ⌘S",
      state: "assigned",
      overridden: true,
    });
  });

  it("produces explicit 单击 / 双击 / 长按 rows and stacks multi-row cards without overlap", () => {
    const commonMap = new Map([["volume_up", "音量 +"]]);
    const vol = makeButton("btn-vol", "按键 14", [0.8, 0.2, 0.12, 0.06]);
    vol.action = { kind: "common", target: "volume_up" };
    vol.double_action = { kind: "shortcut", keys: ["alt", "cmd", "right"] };
    vol.long_action = { kind: "shortcut", keys: ["alt", "cmd", "space"] };

    const details = calloutDetails(vol, null, commonMap, "darwin");
    expect(details.keyLabel).toBe("按键 14");
    expect(details.rows).toEqual([
      { gesture: "single", badge: "单击", text: "音量 +" },
      { gesture: "double", badge: "双击", text: "⌥⌘→" },
      { gesture: "long", badge: "长按", text: "⌥⌘Space" },
    ]);

    const other = makeButton("btn-vol-down", "按键 15", [0.8, 0.26, 0.12, 0.06]);
    other.action = { kind: "common", target: "volume_up" };
    other.long_action = { kind: "repeat_single" };

    setLanguagePref("en");
    try {
      const enDetails = calloutDetails(vol, null, commonMap, "darwin");
      expect(enDetails.rows).toEqual([
        { gesture: "single", badge: "Tap", text: "Volume +" },
        { gesture: "double", badge: "2×", text: "⌥⌘→" },
        { gesture: "long", badge: "Hold", text: "⌥⌘Space" },
      ]);
      const enRepeat = calloutDetails(other, null, commonMap, "darwin");
      expect(enRepeat.rows[1]).toEqual({ gesture: "long", badge: "Hold", text: "Repeat" });
    } finally {
      setLanguagePref("zh-CN");
    }

    const layout = computeCanvasLayout(
      800,
      640,
      0.38,
      [vol, other],
      (b) => b.name,
      (b) => ({ height: b.id === vol.id ? 3 * LABEL_ROW_H + 8 : 2 * LABEL_ROW_H + 8 })
    );
    const a = layout.items.find((i) => i.id === vol.id)!;
    const b = layout.items.find((i) => i.id === other.id)!;
    expect(a.labelRect.height).toBe(3 * LABEL_ROW_H + 8);
    expect(b.labelRect.y).toBeGreaterThanOrEqual(a.labelRect.y + a.labelRect.height);
  });
});
