import { useId, useState, type ReactNode } from "react";
import { Button } from "react-aria-components";
import {
  Bar,
  BarChart,
  CartesianGrid,
  Cell,
  Line,
  LineChart,
  Pie,
  PieChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
  type TooltipContentProps,
} from "recharts";

import { borderedClass, buttonClass } from "./buttons";
import { fenceContent } from "./fence";
import { PHONE, useMedia } from "./media";

/** The shape of a `chart` block's JSON, which the server checked when the version was published. */
interface Chart {
  type: "bar" | "line" | "pie";
  title?: string;
  /** The row field that holds each row's label. */
  x: string;
  stacked?: boolean;
  series: { field: string; label: string; unit?: string }[];
  data: Record<string, string | number | null>[];
}

type Row = Chart["data"][number];

/** The colours of a chart's series, or of a pie's slices, in order: design tokens, so the dark scheme has its own. */
export const CHART_COLORS = [
  "var(--accent)",
  "var(--agent)",
  "var(--done)",
  "var(--param-ink)",
  "var(--overdue-ink)",
  "var(--tag-sky)",
  "var(--tag-pink)",
  "var(--muted)",
];

// The server checked the chart at publish and stores only a checked one with kind `chart`, so it is trusted here.
function parseChart(text: string): Chart {
  return JSON.parse(fenceContent(text)) as Chart;
}

/** The chart's title, if it has one: the rail heads its threads with it. */
export function chartTitle(text: string): string | undefined {
  return parseChart(text).title;
}

const AXIS_TICK = { fontSize: 11, fill: "var(--muted)" };

/** A number with its series' unit: "12 runs". `null` is a gap, shown as a dash. */
function formatValue(value: string | number | null | undefined, unit?: string): string {
  if (typeof value !== "number") return "–";
  return `${value.toLocaleString()}${unit ? ` ${unit}` : ""}`;
}

/**
 * A `chart` fenced block, drawn from its JSON as a bar, line or pie chart in the Data page's card (ux.md, Documents).
 * Hovering or focusing shows a row's values; on a phone a tap shows them as a line under the title instead. Show data
 * opens a table of every number.
 */
export function ChartBlock({ text }: { text: string }) {
  const chart = parseChart(text);
  const { type, x, series, data } = chart;
  const titleId = useId();
  const phone = useMedia(PHONE);
  const [picked, setPicked] = useState<number | undefined>();
  const [showData, setShowData] = useState(false);
  const pickedRow = picked === undefined ? undefined : data[picked];
  const tap = { bar: "Tap a bar", line: "Tap a point", pie: "Tap a slice" }[type];
  const name = chart.title ?? "Chart";

  const onChartClick = (state: { activeTooltipIndex?: string | number | null }) => {
    // A tap off the marks has no index; Number(null) would be 0, the first row.
    const index = state.activeTooltipIndex == null ? NaN : Number(state.activeTooltipIndex);
    setPicked(Number.isInteger(index) ? index : undefined);
  };
  const margin = { top: 4, right: 4, bottom: 0, left: 0 };
  const axes = (
    <>
      <CartesianGrid vertical={false} stroke="var(--line)" />
      <XAxis dataKey={x} tick={AXIS_TICK} tickLine={false} interval="preserveStartEnd" />
      <YAxis width={40} tickCount={4} tick={AXIS_TICK} tickLine={false} axisLine={false} />
    </>
  );
  const tooltip = (
    <Tooltip
      cursor={type === "bar" ? { fill: "var(--sunken)" } : undefined}
      wrapperStyle={phone ? { display: "none" } : undefined}
      content={(props: TooltipContentProps) => <TooltipBody {...props} chart={chart} />}
    />
  );

  return (
    <section
      aria-labelledby={chart.title ? titleId : undefined}
      aria-label={chart.title ? undefined : "Chart"}
      className="rounded-[14px] border border-line bg-surface p-3"
    >
      {chart.title && (
        <p id={titleId} className="text-sm font-semibold">
          {chart.title}
        </p>
      )}
      {phone && (
        <p className="min-h-5 text-[13px] text-ink-soft">
          {pickedRow ? describe(pickedRow, chart) : `${tap} for its numbers.`}
        </p>
      )}
      <div role="img" aria-label={name} className={`mt-2 w-full ${phone ? "h-[220px]" : "h-[260px]"}`}>
        <ResponsiveContainer width="100%" height="100%">
          {type === "bar" ? (
            <BarChart data={data} margin={margin} onClick={onChartClick}>
              {axes}
              {tooltip}
              {series.map((s, index) => (
                <Bar
                  key={index}
                  dataKey={s.field}
                  name={s.label}
                  fill={CHART_COLORS[index]}
                  stackId={chart.stacked ? "stack" : undefined}
                  isAnimationActive={false}
                />
              ))}
            </BarChart>
          ) : type === "line" ? (
            <LineChart data={data} margin={margin} onClick={onChartClick}>
              {axes}
              {tooltip}
              {series.map((s, index) => (
                <Line
                  key={index}
                  dataKey={s.field}
                  name={s.label}
                  stroke={CHART_COLORS[index]}
                  dot
                  connectNulls={false}
                  isAnimationActive={false}
                />
              ))}
            </LineChart>
          ) : (
            <PieChart>
              {tooltip}
              <Pie
                data={data}
                nameKey={x}
                dataKey={series[0]?.field}
                isAnimationActive={false}
                onClick={(_, index) => setPicked(index)}
              >
                {data.map((_, index) => (
                  <Cell key={index} fill={CHART_COLORS[index % CHART_COLORS.length]} />
                ))}
              </Pie>
            </PieChart>
          )}
        </ResponsiveContainer>
      </div>
      {type === "pie" ? <PieLegend chart={chart} /> : series.length > 1 && <SeriesLegend chart={chart} />}
      <Button
        aria-expanded={showData}
        onPress={() => setShowData(!showData)}
        className={`${buttonClass} ${borderedClass} mt-2 rounded-[9px] px-3 py-1.5 max-sm:min-h-11 max-sm:w-full`}
      >
        {showData ? "Hide data" : "Show data"}
      </Button>
      {showData && <DataTable chart={chart} />}
    </section>
  );
}

/** "Oct 13: 18 runs reached, 1 runs failed": a row's values, the empty ones left out. */
function describe(row: Row, { x, series }: Chart): string {
  const values = series
    .filter((s) => typeof row[s.field] === "number")
    .map((s) => `${formatValue(row[s.field], s.unit)} ${s.label.toLowerCase()}`);
  return `${row[x]}: ${values.join(", ")}`;
}

function SeriesLegend({ chart }: { chart: Chart }) {
  return (
    <ul className="mt-2 flex flex-wrap gap-x-3 gap-y-1 text-xs text-ink-soft">
      {chart.series.map((s, index) => (
        <li key={index} className="flex items-center gap-1.5">
          <Swatch color={CHART_COLORS[index]} />
          {s.label}
        </li>
      ))}
    </ul>
  );
}

/** One entry per slice: "Agents 42 · 61%". */
function PieLegend({ chart }: { chart: Chart }) {
  const series = chart.series[0];
  if (!series) return null;
  const values = chart.data.map((row) => row[series.field]);
  const total = values.reduce<number>((sum, value) => sum + (typeof value === "number" ? value : 0), 0);
  return (
    <ul className="mt-2 flex flex-wrap gap-x-3 gap-y-1 text-xs text-ink-soft">
      {chart.data.map((row, index) => {
        const value = values[index];
        const share = typeof value === "number" && total > 0 ? ` · ${Math.round((value / total) * 100)}%` : "";
        return (
          <li key={index} className="flex items-center gap-1.5">
            <Swatch color={CHART_COLORS[index % CHART_COLORS.length]} />
            {`${row[chart.x]} ${formatValue(value, series.unit)}${share}`}
          </li>
        );
      })}
    </ul>
  );
}

function Swatch({ color }: { color: string | undefined }) {
  return <span aria-hidden="true" className="size-2.5 rounded-sm" style={{ background: color }} />;
}

function TooltipBody({ active, activeIndex, chart }: TooltipContentProps & { chart: Chart }): ReactNode {
  const index = Number(activeIndex);
  const row = chart.data[index];
  if (!active || !row) return null;
  const shown = chart.type === "pie" ? chart.series.slice(0, 1) : chart.series;
  return (
    <div className="rounded-lg border border-line bg-surface px-2.5 py-1.5 text-xs text-ink shadow-md">
      <p className="font-semibold">{row[chart.x]}</p>
      {shown.map((s, position) => {
        if (typeof row[s.field] !== "number") return null;
        const color = chart.type === "pie" ? index % CHART_COLORS.length : position;
        return (
          <p key={position} className="flex items-center gap-1.5">
            <Swatch color={CHART_COLORS[color]} />
            {s.label}: <span className="tabular-nums">{formatValue(row[s.field], s.unit)}</span>
          </p>
        );
      })}
    </div>
  );
}

function DataTable({ chart }: { chart: Chart }) {
  const cell = "border border-line px-2 py-1";
  return (
    <div className="mt-2 overflow-x-auto">
      <table className="border-collapse text-left text-sm">
        <thead>
          <tr>
            <th scope="col" className={`${cell} font-semibold`}>
              {chart.x}
            </th>
            {chart.series.map((s, index) => (
              <th key={index} scope="col" className={`${cell} font-semibold`}>
                {s.unit ? `${s.label} (${s.unit})` : s.label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {chart.data.map((row, index) => (
            <tr key={index}>
              <th scope="row" className={`${cell} font-normal`}>
                {row[chart.x]}
              </th>
              {chart.series.map((s, position) => (
                <td key={position} className={`${cell} tabular-nums`}>
                  {typeof row[s.field] === "number" ? row[s.field]?.toLocaleString() : "–"}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
