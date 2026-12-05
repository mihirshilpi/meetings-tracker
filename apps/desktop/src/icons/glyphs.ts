/**
 * SF-Symbol-like glyphs on a 16×16 grid. Strokes are 1.5 px (Regular weight at
 * 13 pt), round caps and joins; `.fill` variants are solid. Everything uses
 * currentColor so the tint is set by the parent.
 */

export interface GlyphPart {
  d: string;
  /** Filled shape (default is stroked). */
  fill?: boolean;
  strokeWidth?: number;
  /** Paint this part in the opposite of the glyph colour (e.g. the check inside a filled circle). */
  inverse?: boolean;
}

export interface Glyph {
  parts: GlyphPart[];
}

const stroke = (d: string, strokeWidth?: number): GlyphPart => (strokeWidth ? { d, strokeWidth } : { d });
const fill = (d: string): GlyphPart => ({ d, fill: true });
const inverse = (d: string, strokeWidth = 1.5): GlyphPart => ({ d, inverse: true, strokeWidth });
const circle = (cx: number, cy: number, r: number): string =>
  `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${r * 2} 0a${r} ${r} 0 1 0 ${-r * 2} 0Z`;
const roundedRect = (x: number, y: number, w: number, h: number, r: number): string =>
  `M${x + r} ${y}h${w - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}v${h - 2 * r}a${r} ${r} 0 0 1 ${-r} ${r}h${-(w - 2 * r)}a${r} ${r} 0 0 1 ${-r} ${-r}v${-(h - 2 * r)}a${r} ${r} 0 0 1 ${r} ${-r}Z`;

export const glyphs = {
  /* Library */
  "tray.full": {
    parts: [
      stroke("M2.5 9.5h3.2l.9 1.6h2.8l.9-1.6h3.2M2.5 9.5v2.3a1.7 1.7 0 0 0 1.7 1.7h7.6a1.7 1.7 0 0 0 1.7-1.7V9.5L11.9 4.9a1 1 0 0 0-.9-.6H5a1 1 0 0 0-.9.6Z"),
      stroke("M5.3 7h5.4M6 2.5h4"),
    ],
  },
  calendar: {
    parts: [
      stroke(roundedRect(2.5, 3.5, 11, 10, 1.6)),
      stroke("M2.5 6.5h11"),
      fill("M5 8.5h1.5v1.5H5zM7.25 8.5h1.5v1.5h-1.5zM9.5 8.5H11v1.5H9.5zM5 10.75h1.5v1.5H5zM7.25 10.75h1.5v1.5h-1.5z"),
    ],
  },
  "calendar.badge.clock": {
    parts: [
      stroke("M8.5 13.5H4.1a1.6 1.6 0 0 1-1.6-1.6V5.1a1.6 1.6 0 0 1 1.6-1.6h7.8a1.6 1.6 0 0 1 1.6 1.6V7.6"),
      stroke("M2.5 6.5h11"),
      stroke(circle(11.5, 11.5, 3)),
      stroke("M11.5 9.9v1.7l1.2.8"),
    ],
  },
  gearshape: {
    parts: [
      stroke(
        "M6.9 2.6a1 1 0 0 1 2.2 0l.2.9a4.8 4.8 0 0 1 1 .5l.9-.3a1 1 0 0 1 1.3.5l.5.9a1 1 0 0 1-.3 1.3l-.7.6a4.6 4.6 0 0 1 0 1.1l.7.6a1 1 0 0 1 .3 1.3l-.5.9a1 1 0 0 1-1.3.5l-.9-.3a4.8 4.8 0 0 1-1 .5l-.2.9a1 1 0 0 1-2.2 0l-.2-.9a4.8 4.8 0 0 1-1-.5l-.9.3a1 1 0 0 1-1.3-.5l-.5-.9a1 1 0 0 1 .3-1.3l.7-.6a4.6 4.6 0 0 1 0-1.1l-.7-.6a1 1 0 0 1-.3-1.3l.5-.9a1 1 0 0 1 1.3-.5l.9.3a4.8 4.8 0 0 1 1-.5Z",
        1.4,
      ),
      stroke(circle(8, 8, 2)),
    ],
  },
  /* Privacy & Security (Settings › Permissions tile) */
  "hand.raised": {
    parts: [
      fill(
        "M4.9 10V4.2a.75.75 0 0 1 1.5 0v4h.6V3.2a.75.75 0 0 1 1.5 0v5h.6V3.9a.75.75 0 0 1 1.5 0v4.3h.6V5.7a.75.75 0 0 1 1.5 0v4.6c0 2.5-1.7 4.2-4.2 4.2h-.4c-1.5 0-2.8-.7-3.6-1.9L2.7 10.1a.8.8 0 0 1 1.3-.9Z",
      ),
    ],
  },
  "sidebar.left": {
    parts: [stroke(roundedRect(2, 3.5, 12, 9, 1.6)), stroke("M6 3.5v9"), stroke("M3.6 5.8h1M3.6 7.6h1M3.6 9.4h1")],
  },

  /* Search */
  magnifyingglass: { parts: [stroke(circle(7, 7, 4.25), 1.6), stroke("M10.2 10.2 13.6 13.6", 1.6)] },
  "xmark.circle.fill": { parts: [fill(circle(8, 8, 6.5)), inverse("M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4", 1.4)] },
  "exclamationmark.circle.fill": { parts: [fill(circle(8, 8, 6.5)), inverse("M8 4.6v4", 1.6), inverse("M8 11.3v0", 1.9)] },

  /* Toolbar */
  "square.and.arrow.up": {
    parts: [stroke("M5.5 6.5H4.5a1.2 1.2 0 0 0-1.2 1.2v4.6a1.2 1.2 0 0 0 1.2 1.2h7a1.2 1.2 0 0 0 1.2-1.2V7.7a1.2 1.2 0 0 0-1.2-1.2h-1"), stroke("M8 10V2.4M5.4 5l2.6-2.6L10.6 5")],
  },
  "square.and.arrow.down": {
    parts: [stroke("M5.5 6.5H4.5a1.2 1.2 0 0 0-1.2 1.2v4.6a1.2 1.2 0 0 0 1.2 1.2h7a1.2 1.2 0 0 0 1.2-1.2V7.7a1.2 1.2 0 0 0-1.2-1.2h-1"), stroke("M8 2.4V10M5.4 7.4 8 10l2.6-2.6")],
  },
  "ellipsis.circle": { parts: [stroke(circle(8, 8, 6)), fill(circle(5, 8, 0.95)), fill(circle(8, 8, 0.95)), fill(circle(11, 8, 0.95))] },
  ellipsis: { parts: [fill(circle(3.5, 8, 1.1)), fill(circle(8, 8, 1.1)), fill(circle(12.5, 8, 1.1))] },

  /* Recording */
  "record.circle": { parts: [stroke(circle(8, 8, 6)), fill(circle(8, 8, 3))] },
  "circle.fill": { parts: [fill(circle(8, 8, 4))] },
  "stop.fill": { parts: [fill(roundedRect(3.5, 3.5, 9, 9, 1.4))] },
  "play.fill": { parts: [fill("M4.6 3.3a.8.8 0 0 1 1.2-.7l7 4.7a.8.8 0 0 1 0 1.4l-7 4.7a.8.8 0 0 1-1.2-.7Z")] },
  "pause.fill": { parts: [fill(roundedRect(3.5, 3, 3.3, 10, 0.9)), fill(roundedRect(9.2, 3, 3.3, 10, 0.9))] },
  mic: {
    parts: [stroke(roundedRect(5.75, 2, 4.5, 8, 2.25)), stroke("M3.5 8a4.5 4.5 0 0 0 9 0"), stroke("M8 12.5V14.5M5.8 14.5h4.4")],
  },
  waveform: { parts: [stroke("M2.5 7v2M5.25 4.5v7M8 2.5v11M10.75 5.5v5M13.5 6.5v3")] },
  "speaker.wave.2": {
    parts: [
      fill("M2.5 6.4a.6.6 0 0 1 .6-.6h1.7l2.9-2.6a.5.5 0 0 1 .8.4v8.8a.5.5 0 0 1-.8.4L4.8 10.2H3.1a.6.6 0 0 1-.6-.6Z"),
      stroke("M10.3 5.7a3.3 3.3 0 0 1 0 4.6M12.4 3.9a6.1 6.1 0 0 1 0 8.2"),
    ],
  },

  /* Screens and people */
  "rectangle.inset.filled.and.person.filled": {
    parts: [
      stroke("M9.5 12.5H3.6A1.6 1.6 0 0 1 2 10.9V4.6A1.6 1.6 0 0 1 3.6 3h8.8A1.6 1.6 0 0 1 14 4.6v3.6"),
      fill("M4 5h8v3.5H4z"),
      fill(circle(12, 10.6, 1.4)),
      fill("M9.6 14.3a2.4 2.4 0 0 1 4.8 0Z"),
    ],
  },
  "rectangle.dashed": {
    parts: [stroke("M4.6 3.5h-.9A1.2 1.2 0 0 0 2.5 4.7v.9M6.9 3.5h2.2M11.4 3.5h.9a1.2 1.2 0 0 1 1.2 1.2v.9M13.5 7.9v.9M13.5 11.3v.9a1.2 1.2 0 0 1-1.2 1.2h-.9M9.1 13.4H6.9M4.6 13.4h-.9a1.2 1.2 0 0 1-1.2-1.2v-.9M2.5 8.8v-.9")],
  },
  person: { parts: [stroke(circle(8, 5.25, 2.75)), stroke("M2.9 13.5a5.1 5.1 0 0 1 10.2 0Z")] },
  "person.fill": { parts: [fill(circle(8, 5.25, 2.9)), fill("M2.6 14a5.4 5.4 0 0 1 10.8 0Z")] },
  accessibility: {
    parts: [stroke(circle(8, 8, 6)), fill(circle(8, 4.9, 0.95)), stroke("M5 7l3 .5 3-.5M8 7.5v2.3l-1.3 2.4M8 9.8l1.3 2.4", 1.3)],
  },

  /* Status */
  checkmark: { parts: [stroke("M3.2 8.6l3 3L12.8 4.6", 1.7)] },
  "checkmark.circle.fill": { parts: [fill(circle(8, 8, 6.5)), inverse("M5.2 8.3l1.9 1.9 3.8-4.2", 1.5)] },
  xmark: { parts: [stroke("M4 4l8 8M12 4l-8 8", 1.6)] },
  "exclamationmark.triangle.fill": {
    parts: [fill("M7.1 2.5a1 1 0 0 1 1.8 0l5.2 9.6a1 1 0 0 1-.9 1.5H2.8a1 1 0 0 1-.9-1.5Z"), inverse("M8 5.8v3.2", 1.5), inverse("M8 11.3v0", 1.8)],
  },
  "info.circle": { parts: [stroke(circle(8, 8, 6)), stroke("M8 7.3V11", 1.5), fill(circle(8, 5.2, 0.85))] },
  clock: { parts: [stroke(circle(8, 8, 6)), stroke("M8 4.6V8l2.4 1.5")] },

  /* Chevrons and arrows */
  "chevron.left": { parts: [stroke("M10 3.5 5.5 8l4.5 4.5", 1.7)] },
  "chevron.right": { parts: [stroke("M6 3.5 10.5 8 6 12.5", 1.7)] },
  "chevron.up": { parts: [stroke("M3.5 10 8 5.5l4.5 4.5", 1.7)] },
  "chevron.down": { parts: [stroke("M3.5 6 8 10.5 12.5 6", 1.7)] },
  "chevron.up.chevron.down": { parts: [stroke("M5.2 6.2 8 3.4l2.8 2.8M5.2 9.8 8 12.6l2.8-2.8", 1.5)] },
  "arrow.down": { parts: [stroke("M8 2.5v11M3.8 9.3 8 13.5l4.2-4.2", 1.6)] },
  "arrow.right": { parts: [stroke("M2.5 8h11M9.3 3.8 13.5 8l-4.2 4.2", 1.6)] },
  plus: { parts: [stroke("M8 3v10M3 8h10", 1.6)] },
  minus: { parts: [stroke("M3 8h10", 1.6)] },

  /* Documents */
  doc: { parts: [stroke("M9 2.5H4.7A1.2 1.2 0 0 0 3.5 3.7v8.6a1.2 1.2 0 0 0 1.2 1.2h6.6a1.2 1.2 0 0 0 1.2-1.2V6Z"), stroke("M9 2.5V6h3.5")] },
  "doc.on.doc": {
    parts: [stroke("M6.5 4.5v-1a1 1 0 0 1 1-1h3.4l2.6 2.6v5.4a1 1 0 0 1-1 1h-1"), stroke("M3.5 5.5h4.4l2.6 2.6v4.4a1 1 0 0 1-1 1H3.5a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1Z")],
  },
  "text.alignleft": { parts: [stroke("M2.5 4h11M2.5 7h7M2.5 10h11M2.5 13h5", 1.5)] },
  folder: { parts: [stroke("M2.5 5a1.2 1.2 0 0 1 1.2-1.2h2.7l1.4 1.5h4.5A1.2 1.2 0 0 1 13.5 6.5v5.3a1.2 1.2 0 0 1-1.2 1.2H3.7a1.2 1.2 0 0 1-1.2-1.2Z")] },
  link: { parts: [stroke("M6.6 9.4 9.4 6.6M7.2 4.9l1.3-1.3a2.6 2.6 0 0 1 3.7 3.7l-1.3 1.3M8.8 11.1l-1.3 1.3a2.6 2.6 0 0 1-3.7-3.7l1.3-1.3")] },
  trash: {
    parts: [stroke("M3 4.5h10M6.2 4.5V3.3a.8.8 0 0 1 .8-.8h2a.8.8 0 0 1 .8.8v1.2"), stroke("M4.2 4.5l.6 8a1.1 1.1 0 0 0 1.1 1h4.2a1.1 1.1 0 0 0 1.1-1l.6-8"), stroke("M6.7 7v4M9.3 7v4", 1.3)],
  },
  star: { parts: [stroke("M8 2.6l1.7 3.5 3.8.5-2.8 2.7.7 3.8L8 11.3l-3.4 1.8.7-3.8-2.8-2.7 3.8-.5Z")] },
  "star.fill": { parts: [fill("M8 2.6l1.7 3.5 3.8.5-2.8 2.7.7 3.8L8 11.3l-3.4 1.8.7-3.8-2.8-2.7 3.8-.5Z")] },
  "square.on.square": {
    parts: [stroke(roundedRect(2.5, 5.5, 8, 8, 1.2)), stroke("M5.5 5.5V3.7a1.2 1.2 0 0 1 1.2-1.2h5.6a1.2 1.2 0 0 1 1.2 1.2v5.6a1.2 1.2 0 0 1-1.2 1.2h-1.8")],
  },
  "externaldrive": { parts: [stroke(roundedRect(2, 6, 12, 5, 1.4)), stroke("M3.5 6l1.4-2.6h6.2L12.5 6"), fill(circle(11.7, 8.5, 0.8))] },
  /* Live feed: a dot sending in both directions. */
  "dot.radiowaves": {
    parts: [
      fill(circle(8, 8, 1.6)),
      stroke("M5.4 5.4a3.7 3.7 0 0 0 0 5.2M10.6 5.4a3.7 3.7 0 0 1 0 5.2"),
      stroke("M3.4 3.4a6.5 6.5 0 0 0 0 9.2M12.6 3.4a6.5 6.5 0 0 1 0 9.2"),
    ],
  },
  pencil: { parts: [stroke("M10.6 3.1a1.3 1.3 0 0 1 1.8 0l.5.5a1.3 1.3 0 0 1 0 1.8L6.2 12.1l-3 .7.7-3Z"), stroke("M9.5 4.2l2.3 2.3")] },
  flag: { parts: [stroke("M4 13.5V2.8"), stroke("M4 3.3c2.6-1.4 4.2 1.2 7.5-.1v5.6c-3.3 1.3-4.9-1.3-7.5.1Z")] },
  "flag.fill": { parts: [stroke("M4 13.5V2.8"), fill("M4 3.3c2.6-1.4 4.2 1.2 7.5-.1v5.6c-3.3 1.3-4.9-1.3-7.5.1Z"), stroke("M4 3.3c2.6-1.4 4.2 1.2 7.5-.1v5.6c-3.3 1.3-4.9-1.3-7.5.1Z")] },
  "person.2": {
    parts: [
      stroke(circle(6, 5.4, 2.1)),
      stroke("M2 13c.3-2.3 1.9-3.6 4-3.6s3.7 1.3 4 3.6"),
      stroke("M10.4 3.5a2.1 2.1 0 0 1 0 3.9M11.6 9.6c1.3.4 2.2 1.6 2.4 3.4"),
    ],
  },
  textformat: { parts: [stroke("M2.5 12.5 5.6 4h.8l3.1 8.5M3.6 9.8h4.8"), stroke("M13.5 12.5V8.9a1.9 1.9 0 0 0-3.4-1.1M13.5 10.6c-1.6-.5-3.3 0-3.3 1.1 0 1.300 2.500 1.300 3.300-.2")] },
  sparkle: { parts: [fill("M8 2.3c.3 2.9 1.5 4.4 4.7 5.7-3.2 1.3-4.4 2.8-4.7 5.7-.3-2.9-1.5-4.4-4.7-5.7C6.5 6.7 7.7 5.2 8 2.3Z")] },
} satisfies Record<string, Glyph>;

export type IconName = keyof typeof glyphs;
export const iconNames = Object.keys(glyphs) as IconName[];
