/**
 * Pure geometric layout algorithm for RemoteCanvas non-crossing elbow leader lines.
 * Ported from 0.3.2 `canvas.py` and refined with row-gutter routing so inner-column keys
 * route cleanly along the empty inter-row gap instead of slicing across neighboring buttons.
 */

import type { ButtonData } from "./types";

export const LABEL_H = 24;
export const LABEL_ROW_H = 18;
export const LABEL_GAP = 4;
export const LABEL_MAX_W = 228;
export const ELBOW = 18;
export const COLUMN = 44;
export const ROW_TOL = 0.02;
export const ROW_OFFSET = 4.0;
export const CENTRE_BAND = 0.08;
export const NEAR_ROWS = 0.06;

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface CalloutLayoutItem {
  id: string;
  side: 0 | 1;
  hotspot: Rect;
  anchor: Point;
  elbow: Point;
  target: Point;
  /** Ordered polyline vertices from hotspot anchor to callout edge. */
  points: Point[];
  labelRect: Rect;
}

export interface CanvasLayoutResult {
  imageRect: Rect;
  items: CalloutLayoutItem[];
  minHeight: number;
}

export function computeImageRect(
  canvasWidth: number,
  canvasHeight: number,
  imageAspectRatio: number
): Rect {
  const ratio = Number.isFinite(imageAspectRatio) && imageAspectRatio > 0.1 ? imageAspectRatio : 0.38;
  const marginX = Math.min(300, Math.max(196, canvasWidth * 0.3));
  const availW = Math.max(80, canvasWidth - marginX * 2);
  const availH = Math.max(80, canvasHeight - 32);
  const width = Math.min(availW, availH * ratio);
  const height = width / ratio;
  return {
    x: (canvasWidth - width) / 2,
    y: (canvasHeight - height) / 2,
    width,
    height,
  };
}

export function computeHotspotRect(imageRect: Rect, btnRect: [number, number, number, number]): Rect {
  const [rx, ry, rw, rh] = btnRect;
  return {
    x: imageRect.x + rx * imageRect.width,
    y: imageRect.y + ry * imageRect.height,
    width: rw * imageRect.width,
    height: rh * imageRect.height,
  };
}

export function splitSides(buttons: ButtonData[]): { 0: ButtonData[]; 1: ButtonData[] } {
  const sides: { 0: ButtonData[]; 1: ButtonData[] } = { 0: [], 1: [] };
  const middle: ButtonData[] = [];

  for (const b of buttons) {
    const cx = b.rect[0] + b.rect[2] / 2;
    if (Math.abs(cx - 0.5) < CENTRE_BAND) {
      middle.push(b);
    } else {
      sides[cx < 0.5 ? 0 : 1].push(b);
    }
  }

  const cy = (b: ButtonData) => b.rect[1] + b.rect[3] / 2;
  middle.sort((a, b) => cy(a) - cy(b));

  for (const b of middle) {
    const near0 = sides[0].filter((o) => Math.abs(cy(o) - cy(b)) < NEAR_ROWS).length;
    const near1 = sides[1].filter((o) => Math.abs(cy(o) - cy(b)) < NEAR_ROWS).length;
    const goLeft = near0 < near1 || (near0 === near1 && sides[0].length <= sides[1].length);
    sides[goLeft ? 0 : 1].push(b);
  }

  return sides;
}

interface RowEntry {
  button: ButtonData;
  hotspot: Rect;
  anchor: Point;
  /** Y coordinate of the horizontal run exiting toward the elbow. */
  exitY: number;
  /** Optional intermediate corner when routing through an inter-row gutter. */
  gutterCorner?: Point;
}

function buildSideRows(buttons: ButtonData[], side: 0 | 1, imageRect: Rect): RowEntry[] {
  const items = buttons.map((button) => {
    const hotspot = computeHotspotRect(imageRect, button.rect);
    return { button, hotspot, centerY: hotspot.y + hotspot.height / 2 };
  });
  items.sort((a, b) => a.centerY - b.centerY);

  const tolerance = ROW_TOL * imageRect.height;
  const groups: (typeof items)[] = [];
  for (const item of items) {
    const lastGroup = groups[groups.length - 1];
    if (lastGroup && Math.abs(item.centerY - lastGroup[0].centerY) <= tolerance) {
      lastGroup.push(item);
    } else {
      groups.push([item]);
    }
  }

  const result: RowEntry[] = [];
  for (const group of groups) {
    // Outer key (nearest the label column) takes rank 0 and exits directly from its side edge.
    // Inner keys (rank >= 1) exit from their bottom edge into the clean inter-row gutter so
    // their horizontal run passes BELOW the outer button rather than cutting across its label.
    group.sort((a, b) =>
      side === 0
        ? a.hotspot.x - b.hotspot.x
        : b.hotspot.x + b.hotspot.width - (a.hotspot.x + a.hotspot.width)
    );
    const maxBottom = Math.max(...group.map((g) => g.hotspot.y + g.hotspot.height));

    group.forEach((item, rank) => {
      if (rank === 0) {
        const x = side === 0 ? item.hotspot.x : item.hotspot.x + item.hotspot.width;
        const y = item.centerY;
        result.push({
          button: item.button,
          hotspot: item.hotspot,
          anchor: { x, y },
          exitY: y,
        });
      } else {
        const gutterY = maxBottom + 3 + (rank - 1) * ROW_OFFSET;
        const anchorX = item.hotspot.x + item.hotspot.width / 2;
        const anchorY = item.hotspot.y + item.hotspot.height;
        result.push({
          button: item.button,
          hotspot: item.hotspot,
          anchor: { x: anchorX, y: anchorY },
          exitY: gutterY,
          gutterCorner: { x: anchorX, y: gutterY },
        });
      }
    });
  }

  return result;
}

export function estimateTextWidth(text: string): number {
  let px = 0;
  for (const ch of text) {
    px += ch.charCodeAt(0) > 0x7f ? 12.2 : 7.2;
  }
  return Math.ceil(px);
}

function estimateLabelWidth(text: string): number {
  return 24 + estimateTextWidth(text);
}

export interface CalloutSizeHint {
  width?: number;
  height: number;
}

export function computeCanvasLayout(
  canvasWidth: number,
  canvasHeight: number,
  imageAspectRatio: number,
  buttons: ButtonData[],
  labelForButton: (btn: ButtonData) => string,
  sizeForButton?: (btn: ButtonData) => CalloutSizeHint
): CanvasLayoutResult {
  const imageRect = computeImageRect(canvasWidth, canvasHeight, imageAspectRatio);
  const sides = splitSides(buttons);
  const top = 10;
  const bottom = Math.max(top + LABEL_H, canvasHeight - 10);
  const availH = Math.max(LABEL_H, bottom - top);
  const items: CalloutLayoutItem[] = [];
  let maxSideHeight = 0;

  for (const side of [0, 1] as const) {
    const sideButtons = sides[side];
    if (sideButtons.length === 0) continue;

    const rows = buildSideRows(sideButtons, side, imageRect);
    const sizeHints = rows.map((r) => sizeForButton?.(r.button));
    const rawHeights = sizeHints.map((h) => Math.max(LABEL_H, h?.height ?? LABEL_H));
    const sumH = rawHeights.reduce((acc, h) => acc + h, 0);
    const naturalTotal = sumH + LABEL_GAP * Math.max(0, rows.length - 1);
    maxSideHeight = Math.max(maxSideHeight, naturalTotal);

    // Keep heights faithful when there is room; only compress proportionally on ultra-dense layouts.
    let heights = rawHeights;
    let gap = LABEL_GAP;
    if (naturalTotal > availH && rows.length > 0) {
      if (sumH <= availH && rows.length > 1) {
        gap = (availH - sumH) / (rows.length - 1);
      } else {
        gap = rows.length > 1 ? 2 : 0;
        const scale = Math.max(0.5, (availH - gap * Math.max(0, rows.length - 1)) / Math.max(1, sumH));
        heights = rawHeights.map((h) => Math.max(16, h * scale));
      }
    }

    const ys = rows.map((r, i) => r.exitY - heights[i] / 2);
    for (let i = 0; i < ys.length; i++) {
      ys[i] = Math.max(ys[i], i === 0 ? top : ys[i - 1] + heights[i - 1] + gap);
    }
    const lastIdx = ys.length - 1;
    const overflow = ys[lastIdx] + heights[lastIdx] - bottom;
    if (overflow > 0) {
      ys[lastIdx] -= overflow;
      for (let i = lastIdx - 1; i >= 0; i--) {
        ys[i] = Math.min(ys[i], ys[i + 1] - heights[i] - gap);
      }
    }

    const margin = side === 0 ? imageRect.x : canvasWidth - (imageRect.x + imageRect.width);
    const gapX = Math.max(COLUMN, margin - LABEL_MAX_W - 10);
    const elbowX = side === 0 ? imageRect.x - ELBOW : imageRect.x + imageRect.width + ELBOW;
    const columnX = side === 0 ? imageRect.x - gapX : imageRect.x + imageRect.width + gapX;
    const room = side === 0 ? columnX - 8 : canvasWidth - 8 - columnX;

    rows.forEach((row, i) => {
      const y = ys[i];
      const h = heights[i];
      const text = labelForButton(row.button);
      const rawW = sizeHints[i]?.width ?? estimateLabelWidth(text);
      const width = Math.max(44, Math.min(rawW, LABEL_MAX_W, Math.max(44, room)));
      const labelX = side === 0 ? columnX - width : columnX;
      const elbow: Point = { x: elbowX, y: row.exitY };
      const target: Point = { x: columnX, y: y + h / 2 };
      const points: Point[] = row.gutterCorner
        ? [row.anchor, row.gutterCorner, elbow, target]
        : [row.anchor, elbow, target];

      items.push({
        id: row.button.id,
        side,
        hotspot: row.hotspot,
        anchor: row.anchor,
        elbow,
        target,
        points,
        labelRect: { x: labelX, y, width, height: h },
      });
    });
  }

  return {
    imageRect,
    items,
    minHeight: Math.max(460, Math.ceil(maxSideHeight) + 20),
  };
}
