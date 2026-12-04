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
  XAxis,
  YAxis,
  type TooltipContentProps,
} from "recharts";

import { borderedClass, buttonClass } from "./buttons";
import {
  CHART_MARGIN,
  ChartCard,
  Legend,
  LegendEntry,
  PhoneHint,
  TooltipBox,
  TooltipValue,
  X_AXIS,
  Y_AXIS,
  chartTooltip,
  useChartPick,
} from "./chartParts";
import { fenceContent } from "./fence";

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
const CHART_COLORS = [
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
  const { phone, pickedRow, setPicked, onChartClick } = useChartPick(data);
  const [showData, setShowData] = useState(false);
  const tap = { bar: "Tap a bar", line: "Tap a point", pie: "Tap a slice" }[type];
  const name = chart.title ?? "Chart";

  const axes = (
    <>
      <CartesianGrid vertical={false} stroke="var(--line)" />
      <XAxis dataKey={x} {...X_AXIS} />
      <YAxis {...Y_AXIS} />
    </>
  );
  const tooltip = chartTooltip({
    phone,
    bars: type === "bar",
    content: (props: TooltipContentProps) => <TooltipBody {...props} chart={chart} />,
  });

  return (
    <ChartCard labelledBy={chart.title ? titleId : undefined} label={chart.title ? undefined : "Chart"}>
      {chart.title && (
        <p id={titleId} className="text-sm font-semibold">
          {chart.title}
        </p>
      )}
      {phone && <PhoneHint>{pickedRow ? describe(pickedRow, chart) : `${tap} for its numbers.`}</PhoneHint>}
      <div className={`mt-2 w-full ${phone ? "h-[220px]" : "h-[260px]"}`}>
        <ResponsiveContainer width="100%" height="100%">
          {type === "bar" ? (
            <BarChart data={data} title={name} margin={CHART_MARGIN} onClick={onChartClick}>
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
            <LineChart data={data} title={name} margin={CHART_MARGIN} onClick={onChartClick}>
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
            <PieChart title={name}>
              {tooltip}
              <Pie
                data={data}
                nameKey={x}
                dataKey={series[0]?.field}
                isAnimationActive={false}
                onClick={(_, index) => setPicked(index)}
              >
                {data.map((_, index) => (
                  <Cell key={index} fill={CHART_COLORS[index]} />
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
    </ChartCard>
  );
}

/** "Oct 13: 18 runs reached, 1 runs failed": a row's values, the empty ones left out. */
function describe(row: Row, { x, series }: Chart): string {
  const values = series
    .filter((s) => typeof row[s.field] === "number")
    .map((s) => `${formatValue(row[s.field], s.unit)} ${s.label}`);
  return `${row[x]}: ${values.join(", ")}`;
}

function SeriesLegend({ chart }: { chart: Chart }) {
  return (
    <Legend>
      {chart.series.map((s, index) => (
        <LegendEntry key={index} color={CHART_COLORS[index]}>
          {s.label}
        </LegendEntry>
      ))}
    </Legend>
  );
}

/** One entry per slice: "Agents 42 · 61%". */
function PieLegend({ chart }: { chart: Chart }) {
  const series = chart.series[0];
  if (!series) return null;
  const values = chart.data.map((row) => row[series.field]);
  const total = values.reduce<number>((sum, value) => sum + (typeof value === "number" ? value : 0), 0);
  return (
    <Legend>
      {chart.data.map((row, index) => {
        const value = values[index];
        const share = typeof value === "number" && total > 0 ? ` · ${Math.round((value / total) * 100)}%` : "";
        return (
          <LegendEntry key={index} color={CHART_COLORS[index]}>
            {`${row[chart.x]} ${formatValue(value, series.unit)}${share}`}
          </LegendEntry>
        );
      })}
    </Legend>
  );
}

function TooltipBody({ active, activeIndex, chart }: TooltipContentProps & { chart: Chart }): ReactNode {
  const index = Number(activeIndex);
  const row = chart.data[index];
  if (!active || !row) return null;
  const shown = chart.type === "pie" ? chart.series.slice(0, 1) : chart.series;
  return (
    <TooltipBox title={row[chart.x]}>
      {shown.map((s, position) => {
        if (typeof row[s.field] !== "number") return null;
        const color = chart.type === "pie" ? index : position;
        return (
          <TooltipValue
            key={position}
            color={CHART_COLORS[color]}
            label={s.label}
            value={formatValue(row[s.field], s.unit)}
          />
        );
      })}
    </TooltipBox>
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
