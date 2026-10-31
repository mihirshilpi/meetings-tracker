/**
 * A small windowing hook for the transcript (UI-SPEC §4 performance budget:
 * one row per group, estimated size from character count, measured after
 * mount). Measured sizes are kept in a ref; prefix sums are rebuilt lazily so
 * a 3-hour meeting (≈ 1500 rows) stays cheap per scroll frame.
 */
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";

export interface VirtualRange {
  start: number;
  end: number; // exclusive
}

export interface VirtualRows {
  range: VirtualRange;
  totalHeight: number;
  offsetOf(index: number): number;
  sizeOf(index: number): number;
  /** Row ref callback: measures the element and re-renders when its height changed. */
  measure(index: number): (el: HTMLElement | null) => void;
  /** Index of the row whose top edge is nearest to `fraction` of the viewport height. */
  anchorIndex(fraction: number): number;
  /** scrollTop that places row `index` at `fraction` of the viewport. */
  scrollTopFor(index: number, fraction: number): number;
  viewportHeight: number;
  scrollTop: number;
}

interface Options {
  count: number;
  estimate(index: number): number;
  scrollRef: RefObject<HTMLElement | null>;
  overscan?: number;
  /** Invalidate all measurements (new meeting, new generation). */
  resetKey: string | number;
}

const noSizes: ReadonlyMap<number, number> = new Map();

export function useVirtualRows({ count, estimate, scrollRef, overscan = 6, resetKey }: Options): VirtualRows {
  // Measured heights live in state (keyed by `resetKey`) so render only reads
  // committed values; ref callbacks batch new measurements into `pending` and
  // flush them once per animation frame.
  const [measured, setMeasured] = useState<{ key: string | number; sizes: ReadonlyMap<number, number> }>(() => ({ key: resetKey, sizes: noSizes }));
  const sizes = measured.key === resetKey ? measured.sizes : noSizes;
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(0);
  const pending = useRef<{ key: string | number; sizes: Map<number, number> } | null>(null);
  const frame = useRef<number | null>(null);

  // Prefix sums, rebuilt when a measurement lands or the row count changes.
  const offsets = useMemo(() => {
    const out = new Float64Array(count + 1);
    let acc = 0;
    for (let i = 0; i < count; i += 1) {
      out[i] = acc;
      acc += sizes.get(i) ?? estimate(i);
    }
    out[count] = acc;
    return out;
  }, [count, estimate, sizes]);

  const flush = useCallback(() => {
    frame.current = null;
    const batch = pending.current;
    pending.current = null;
    if (!batch) return;
    setMeasured((prev) => {
      const next = new Map(prev.key === batch.key ? prev.sizes : noSizes);
      for (const [i, h] of batch.sizes) next.set(i, h);
      return { key: batch.key, sizes: next };
    });
  }, []);

  // Cancel a pending flush on unmount. Reset the handle too: StrictMode's mount → unmount → mount
  // would otherwise leave a cancelled frame id behind and no later measurement would be scheduled.
  useEffect(
    () => () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
    },
    [],
  );

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    setViewportHeight(el.clientHeight);
    setScrollTop(el.scrollTop);
    const ro = new ResizeObserver(() => setViewportHeight(el.clientHeight));
    ro.observe(el);
    let raf: number | null = null;
    const onScroll = () => {
      if (raf !== null) return;
      raf = requestAnimationFrame(() => {
        raf = null;
        setScrollTop(el.scrollTop);
      });
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      ro.disconnect();
      el.removeEventListener("scroll", onScroll);
      if (raf !== null) cancelAnimationFrame(raf);
    };
  }, [scrollRef]);

  const total = offsets[count] ?? 0;

  const lowerBound = useCallback(
    (y: number): number => {
      let lo = 0;
      let hi = count - 1;
      let ans = count;
      while (lo <= hi) {
        const mid = (lo + hi) >> 1;
        const end = (offsets[mid] ?? 0) + (sizes.get(mid) ?? estimate(mid));
        if (end > y) {
          ans = mid;
          hi = mid - 1;
        } else lo = mid + 1;
      }
      return Math.min(Math.max(ans, 0), Math.max(count - 1, 0));
    },
    [count, offsets, estimate, sizes],
  );

  const range = useMemo<VirtualRange>(() => {
    if (count === 0) return { start: 0, end: 0 };
    const first = lowerBound(scrollTop);
    let last = first;
    const bottom = scrollTop + viewportHeight;
    while (last < count - 1 && (offsets[last + 1] ?? 0) < bottom) last += 1;
    return { start: Math.max(0, first - overscan), end: Math.min(count, last + 1 + overscan) };
  }, [count, lowerBound, scrollTop, viewportHeight, offsets, overscan]);

  const measure = useCallback(
    (index: number) => (el: HTMLElement | null) => {
      if (!el) return;
      const h = el.getBoundingClientRect().height;
      if (h <= 0) return;
      const batch = pending.current && pending.current.key === resetKey ? pending.current : null;
      const known = batch?.sizes.get(index) ?? sizes.get(index) ?? -1;
      if (Math.abs(known - h) <= 0.5) return;
      if (batch) batch.sizes.set(index, h);
      else pending.current = { key: resetKey, sizes: new Map([[index, h]]) };
      if (frame.current === null) frame.current = requestAnimationFrame(flush);
    },
    [resetKey, sizes, flush],
  );

  const anchorIndex = useCallback(
    (fraction: number): number => {
      if (count === 0) return 0;
      const target = scrollTop + viewportHeight * fraction;
      let best = lowerBound(target);
      const prev = best - 1;
      if (prev >= 0 && Math.abs((offsets[prev] ?? 0) - target) < Math.abs((offsets[best] ?? 0) - target)) best = prev;
      return best;
    },
    [count, scrollTop, viewportHeight, lowerBound, offsets],
  );

  const scrollTopFor = useCallback(
    (index: number, fraction: number): number => {
      const top = offsets[Math.min(Math.max(index, 0), count)] ?? 0;
      return Math.max(0, top - viewportHeight * fraction);
    },
    [offsets, count, viewportHeight],
  );

  return {
    range,
    totalHeight: total,
    offsetOf: (i) => offsets[i] ?? 0,
    sizeOf: (i) => sizes.get(i) ?? estimate(i),
    measure,
    anchorIndex,
    scrollTopFor,
    viewportHeight,
    scrollTop,
  };
}
