import type { Rng } from "./random";

/**
 * Generates slide-like SVG images as data URLs so the filmstrip, lightbox and
 * frame previews have realistic, distinct content without binary assets.
 */

export interface SlideSpec {
  deck: string; // "Q3 roadmap.pptx"
  slide: number;
  title: string;
  bullets: string[];
  theme: SlideTheme;
}

export interface SlideTheme {
  bg: string;
  fg: string;
  accent: string;
  muted: string;
}

export const slideThemes: readonly SlideTheme[] = [
  { bg: "#FFFFFF", fg: "#1D1D1F", accent: "#0A84FF", muted: "#8E8E93" },
  { bg: "#0F172A", fg: "#F8FAFC", accent: "#38BDF8", muted: "#64748B" },
  { bg: "#F5F0E8", fg: "#2B2118", accent: "#C2410C", muted: "#A8998A" },
  { bg: "#1C1C1E", fg: "#F2F2F7", accent: "#30D158", muted: "#636366" },
  { bg: "#EEF2FF", fg: "#1E1B4B", accent: "#6366F1", muted: "#818CF8" },
];

const esc = (s: string): string =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

function svgDataUrl(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

export function renderSlide(spec: SlideSpec, width: number, height: number): string {
  const { theme } = spec;
  const pad = width * 0.07;
  const titleSize = Math.round(height * 0.085);
  const bodySize = Math.round(height * 0.05);
  const lines = spec.bullets
    .map((b, i) => {
      const y = height * 0.36 + i * bodySize * 1.9;
      return `<circle cx="${pad + bodySize * 0.3}" cy="${y - bodySize * 0.32}" r="${bodySize * 0.14}" fill="${theme.accent}"/>` +
        `<text x="${pad + bodySize}" y="${y}" font-size="${bodySize}" fill="${theme.fg}" opacity="0.85">${esc(b)}</text>`;
    })
    .join("");
  const footer = `${spec.deck} · ${spec.slide}`;
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" ` +
    `font-family="-apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif">` +
    `<rect width="${width}" height="${height}" fill="${theme.bg}"/>` +
    `<rect x="0" y="0" width="${width}" height="${height * 0.012}" fill="${theme.accent}"/>` +
    `<text x="${pad}" y="${height * 0.22}" font-size="${titleSize}" font-weight="600" fill="${theme.fg}">${esc(spec.title)}</text>` +
    lines +
    `<text x="${pad}" y="${height - pad * 0.7}" font-size="${bodySize * 0.7}" fill="${theme.muted}">${esc(footer)}</text>` +
    `<text x="${width - pad}" y="${height - pad * 0.7}" font-size="${bodySize * 0.7}" fill="${theme.muted}" text-anchor="end">${spec.slide}</text>` +
    `</svg>`;
  return svgDataUrl(svg);
}

/** A "shared screen" that is not a deck: a code editor, a browser, a spreadsheet. */
export function renderWindow(kind: "editor" | "browser" | "sheet", title: string, width: number, height: number, rng: Rng): string {
  const dark = kind === "editor";
  const bg = dark ? "#1E1E1E" : "#FFFFFF";
  const fg = dark ? "#D4D4D4" : "#1D1D1F";
  const chrome = dark ? "#2D2D2D" : "#ECECEC";
  const rowH = height * 0.05;
  let body = "";
  if (kind === "editor") {
    const colours = ["#569CD6", "#CE9178", "#DCDCAA", "#9CDCFE", "#C586C0", "#6A9955"];
    for (let i = 0; i < 14; i++) {
      const y = height * 0.14 + i * rowH;
      const indent = rng.int(0, 3) * width * 0.03;
      const segs = rng.int(1, 4);
      let x = width * 0.08 + indent;
      for (let s = 0; s < segs; s++) {
        const w = width * (0.04 + rng.next() * 0.14);
        body += `<rect x="${x}" y="${y}" width="${w}" height="${rowH * 0.42}" rx="${rowH * 0.1}" fill="${rng.pick(colours)}" opacity="0.9"/>`;
        x += w + width * 0.012;
      }
      body += `<text x="${width * 0.03}" y="${y + rowH * 0.4}" font-size="${rowH * 0.5}" fill="#5A5A5A" font-family="Menlo, monospace">${i + 1}</text>`;
    }
  } else if (kind === "sheet") {
    const cols = 7;
    const rows = 16;
    const cw = (width * 0.94) / cols;
    for (let r = 0; r <= rows; r++) {
      const y = height * 0.12 + r * rowH;
      body += `<line x1="${width * 0.03}" y1="${y}" x2="${width * 0.97}" y2="${y}" stroke="#D9D9D9" stroke-width="1"/>`;
      if (r < rows) {
        for (let c = 0; c < cols; c++) {
          const v = c === 0 ? `Row ${r + 1}` : (rng.next() * 10000).toFixed(c % 2 ? 0 : 2);
          body += `<text x="${width * 0.03 + c * cw + cw * 0.1}" y="${y + rowH * 0.7}" font-size="${rowH * 0.48}" fill="${r === 0 ? "#1D1D1F" : "#3A3A3C"}" font-weight="${r === 0 ? 600 : 400}">${v}</text>`;
        }
      }
    }
    for (let c = 0; c <= cols; c++) {
      const x = width * 0.03 + c * cw;
      body += `<line x1="${x}" y1="${height * 0.12}" x2="${x}" y2="${height * 0.12 + rows * rowH}" stroke="#D9D9D9" stroke-width="1"/>`;
    }
  } else {
    body += `<rect x="${width * 0.03}" y="${height * 0.055}" width="${width * 0.94}" height="${rowH * 0.9}" rx="${rowH * 0.3}" fill="#F2F2F7"/>`;
    body += `<text x="${width * 0.06}" y="${height * 0.055 + rowH * 0.62}" font-size="${rowH * 0.5}" fill="#8E8E93">https://${title.toLowerCase().replace(/[^a-z0-9]+/g, "-")}.internal</text>`;
    for (let i = 0; i < 9; i++) {
      const y = height * 0.2 + i * rowH * 1.6;
      body += `<rect x="${width * 0.08}" y="${y}" width="${width * (0.3 + rng.next() * 0.5)}" height="${rowH * 0.5}" rx="${rowH * 0.12}" fill="#E5E5EA"/>`;
    }
    body += `<rect x="${width * 0.08}" y="${height * 0.12}" width="${width * 0.42}" height="${rowH * 1.1}" rx="${rowH * 0.15}" fill="#1D1D1F"/>`;
  }
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" font-family="-apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif">` +
    `<rect width="${width}" height="${height}" fill="${bg}"/>` +
    `<rect width="${width}" height="${height * 0.04}" fill="${chrome}"/>` +
    `<circle cx="${width * 0.018}" cy="${height * 0.02}" r="${height * 0.009}" fill="#FF5F57"/>` +
    `<circle cx="${width * 0.034}" cy="${height * 0.02}" r="${height * 0.009}" fill="#FEBC2E"/>` +
    `<circle cx="${width * 0.05}" cy="${height * 0.02}" r="${height * 0.009}" fill="#28C840"/>` +
    `<text x="${width / 2}" y="${height * 0.027}" font-size="${height * 0.02}" fill="${fg}" opacity="0.7" text-anchor="middle">${esc(title)}</text>` +
    body +
    `</svg>`;
  return svgDataUrl(svg);
}
