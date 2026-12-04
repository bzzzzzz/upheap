import { useId, type ReactNode } from "react";
import { Bar, BarChart, ResponsiveContainer, XAxis, YAxis, type TooltipContentProps } from "recharts";

import type { DataBucket } from "../api/schema";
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

/** One stack of a chart: what it counts, its colour (a design token), and its value in a bucket. */
export interface DataSeries {
  key: string;
  label: string;
  color: string;
  value: (bucket: DataBucket) => number;
}

type Row = Record<string, number | string | boolean>;

/**
 * One chart of the Data page (ux.md, Data): a bar per bucket, stacked when there are several series. Hovering or
 * focusing a bar shows its values; on a phone a tap shows them as a line under the title instead. Every number is also
 * in a table for screen readers.
 */
export function DataChart({
  title,
  buckets,
  series,
  format = String,
  decimals = false,
  empty,
}: {
  title: string;
  buckets: DataBucket[];
  series: DataSeries[];
  format?: (value: number) => string;
  /** Whether the axis may step in fractions, as dollars do: a day's spend is often cents. Counts step in whole numbers. */
  decimals?: boolean;
  /** What to say instead of bars when nothing happened in the whole period. */
  empty: string | null;
}) {
  const titleId = useId();
  const rows: Row[] = buckets.map((bucket) => ({
    label: bucket.label,
    partial: bucket.partial,
    ...Object.fromEntries(series.map((s) => [s.key, s.value(bucket)])),
  }));
  const { phone, pickedRow, onChartClick } = useChartPick(rows);

  return (
    <ChartCard labelledBy={titleId}>
      <h2 id={titleId} className="text-sm font-semibold">
        {title}
      </h2>
      {phone && <PhoneHint>{pickedRow ? describe(pickedRow, series, format) : "Tap a bar for its numbers."}</PhoneHint>}
      {empty !== null ? (
        <p className="flex h-[180px] items-center justify-center text-sm text-muted">{empty}</p>
      ) : (
        <>
          <div className="mt-2 h-[180px]">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={rows} title={title} margin={CHART_MARGIN} onClick={onChartClick}>
                <XAxis dataKey="label" {...X_AXIS} />
                <YAxis {...Y_AXIS} allowDecimals={decimals} tickFormatter={(value: number) => format(value)} />
                {chartTooltip({
                  phone,
                  bars: true,
                  content: (props) => <TooltipBody {...props} rows={rows} series={series} format={format} />,
                })}
                {series.map((s) => (
                  <Bar key={s.key} dataKey={s.key} stackId="stack" fill={s.color} isAnimationActive={false} />
                ))}
              </BarChart>
            </ResponsiveContainer>
          </div>
          {series.length > 1 && (
            <Legend>
              {series.map((s) => (
                <LegendEntry key={s.key} color={s.color}>
                  {s.label}
                </LegendEntry>
              ))}
            </Legend>
          )}
          <table className="sr-only">
            <caption>{title}</caption>
            <thead>
              <tr>
                <th scope="col">Period</th>
                {series.map((s) => (
                  <th key={s.key} scope="col">
                    {s.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={String(row.label)}>
                  <th scope="row">
                    {row.label}
                    {row.partial ? " · so far" : ""}
                  </th>
                  {series.map((s) => (
                    <td key={s.key}>{format(Number(row[s.key]))}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </ChartCard>
  );
}

/** "14 Nov · so far: 2 done, 1 won't do". */
function describe(row: Row, series: DataSeries[], format: (value: number) => string): string {
  return `${rowTitle(row)}: ${series.map((s) => `${format(Number(row[s.key]))} ${s.label.toLowerCase()}`).join(", ")}`;
}

/** "14 Nov · so far": a bucket's label, and whether it is still running. */
function rowTitle(row: Row): string {
  return `${row.label}${row.partial ? " · so far" : ""}`;
}

function TooltipBody({
  active,
  label,
  rows,
  series,
  format,
}: TooltipContentProps & {
  rows: Row[];
  series: DataSeries[];
  format: (value: number) => string;
}): ReactNode {
  const row = rows.find((r) => r.label === label);
  if (!active || !row) return null;
  return (
    <TooltipBox title={rowTitle(row)}>
      {series.map((s) => (
        <TooltipValue key={s.key} color={s.color} label={s.label} value={format(Number(row[s.key]))} />
      ))}
    </TooltipBox>
  );
}
