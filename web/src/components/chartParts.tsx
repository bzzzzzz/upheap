import { useState, type ReactNode } from "react";
import { Tooltip, type TooltipContentProps } from "recharts";

import { PHONE, useMedia } from "./media";

/**
 * The pieces the Data page's charts and a document's chart blocks share, so the two look and behave the same: the
 * card, the phone's tap line, the tooltip, the legend and the axes.
 */

const AXIS_TICK = { fontSize: 11, fill: "var(--muted)" };

export const CHART_MARGIN = { top: 4, right: 4, bottom: 0, left: 0 };

/** The x axis's settings, spread onto `XAxis` with its `dataKey`. */
export const X_AXIS = { tick: AXIS_TICK, tickLine: false, interval: "preserveStartEnd" } as const;

/** The y axis's settings, spread onto `YAxis`. */
export const Y_AXIS = { width: 40, tickCount: 4, tick: AXIS_TICK, tickLine: false, axisLine: false } as const;

/** The card a chart sits in. Give it the title's id, or a label when the chart has no title. */
export function ChartCard({
  labelledBy,
  label,
  children,
}: {
  labelledBy?: string;
  label?: string;
  children: ReactNode;
}) {
  return (
    <section
      aria-labelledby={labelledBy}
      aria-label={label}
      className="rounded-[14px] border border-line bg-surface p-3"
    >
      {children}
    </section>
  );
}

/**
 * Which row a tap picked, for the line under a phone chart's title: a phone has no hover, so its tooltip is hidden and
 * a tap says the numbers instead.
 */
export function useChartPick<R>(rows: R[]) {
  const phone = useMedia(PHONE);
  const [picked, setPicked] = useState<number | undefined>();
  const onChartClick = (state: { activeTooltipIndex?: string | number | null }) => {
    // A tap off the marks has no index; Number(null) would be 0, the first row.
    const index = state.activeTooltipIndex == null ? NaN : Number(state.activeTooltipIndex);
    setPicked(Number.isInteger(index) ? index : undefined);
  };
  const pickedRow = picked === undefined ? undefined : rows[picked];
  return { phone, pickedRow, setPicked, onChartClick };
}

/** The line under a phone chart's title: what to tap, or the picked row's numbers. */
export function PhoneHint({ children }: { children: ReactNode }) {
  return <p className="min-h-5 text-[13px] text-ink-soft">{children}</p>;
}

/** One series' value in a picked row, for `phoneLine`: its label, its raw value, and how the chart writes a number. */
export interface PhoneLineValue {
  label: string;
  value: unknown;
  format: (value: number) => string;
}

/**
 * What the line under a phone chart's title says for the picked row: "Oct 13: Reached 18 runs, Failed 1 runs". Each
 * label comes first and as written, as in the tooltip, since an author's labels hold names and acronyms. A value that
 * isn't a number (a gap) is left out; a zero is shown.
 */
export function phoneLine(title: string, values: PhoneLineValue[]): string {
  const shown = values.flatMap(({ label, value, format }) =>
    typeof value === "number" ? [`${label} ${format(value)}`] : [],
  );
  return `${title}: ${shown.join(", ")}`;
}

/** A chart's tooltip, hidden on a phone, where a tap says the numbers instead. `bars` shades the hovered bar's column. */
export function chartTooltip({
  phone,
  bars,
  content,
}: {
  phone: boolean;
  bars: boolean;
  content: (props: TooltipContentProps) => ReactNode;
}) {
  return (
    <Tooltip
      cursor={bars ? { fill: "var(--sunken)" } : undefined}
      wrapperStyle={phone ? { display: "none" } : undefined}
      content={content}
    />
  );
}

/** The tooltip's box: the row's name, then a `TooltipValue` per series. */
export function TooltipBox({ title, children }: { title: ReactNode; children: ReactNode }) {
  return (
    <div className="rounded-lg border border-line bg-surface px-2.5 py-1.5 text-xs text-ink shadow-md">
      <p className="font-semibold">{title}</p>
      {children}
    </div>
  );
}

/** "■ Done: 2". */
export function TooltipValue({ color, label, value }: { color: string | undefined; label: string; value: string }) {
  return (
    <p className="flex items-center gap-1.5">
      <Swatch color={color} />
      {label}: <span className="tabular-nums">{value}</span>
    </p>
  );
}

/** A chart's legend: a `LegendEntry` per series or slice. */
export function Legend({ children }: { children: ReactNode }) {
  return <ul className="mt-2 flex flex-wrap gap-x-3 gap-y-1 text-xs text-ink-soft">{children}</ul>;
}

export function LegendEntry({ color, children }: { color: string | undefined; children: ReactNode }) {
  return (
    <li className="flex items-center gap-1.5">
      <Swatch color={color} />
      {children}
    </li>
  );
}

function Swatch({ color }: { color: string | undefined }) {
  return <span aria-hidden="true" className="size-2.5 rounded-sm" style={{ background: color }} />;
}
