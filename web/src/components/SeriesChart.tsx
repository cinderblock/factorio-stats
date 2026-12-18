import { useEffect, useRef } from 'react';
import uPlot from 'uplot';
import 'uplot/dist/uPlot.min.css';
import type { Point } from '../api.ts';
import { amount, duration } from '../format.ts';

const PRODUCED = '#f59e0b';
const CONSUMED = '#38bdf8';

/** Produced and consumed per minute over game time. */
export function SeriesChart({ points, height = 260 }: { points: Point[]; height?: number }) {
  const el = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);

  useEffect(() => {
    const target = el.current;
    if (!target) return;
    const opts: uPlot.Options = {
      width: target.clientWidth,
      height,
      scales: { x: { time: false } },
      legend: { live: true },
      cursor: { drag: { x: true, y: false } },
      axes: [
        {
          stroke: '#96a3b3',
          font: '11px ui-monospace, SFMono-Regular, Consolas, monospace',
          grid: { stroke: 'rgba(148, 163, 184, 0.12)', width: 1 },
          ticks: { stroke: 'rgba(148, 163, 184, 0.2)', width: 1 },
          values: (_, ticks) => ticks.map(t => duration(t)),
        },
        {
          stroke: '#96a3b3',
          font: '11px ui-monospace, SFMono-Regular, Consolas, monospace',
          grid: { stroke: 'rgba(148, 163, 184, 0.12)', width: 1 },
          ticks: { stroke: 'rgba(148, 163, 184, 0.2)', width: 1 },
          values: (_, ticks) => ticks.map(t => amount(t)),
          size: 56,
        },
      ],
      series: [
        { label: 'Game time', value: (_, v) => (v == null ? '' : duration(v)) },
        {
          label: 'Produced /min',
          stroke: PRODUCED,
          fill: 'rgba(245, 158, 11, 0.16)',
          width: 2,
          value: (_, v) => (v == null ? '' : amount(v)),
        },
        {
          label: 'Consumed /min',
          stroke: CONSUMED,
          fill: 'rgba(56, 189, 248, 0.10)',
          width: 2,
          value: (_, v) => (v == null ? '' : amount(v)),
        },
      ],
    };
    plot.current = new uPlot(opts, [[], [], []], target);
    const resize = new ResizeObserver(() => {
      if (target.clientWidth > 0) plot.current?.setSize({ width: target.clientWidth, height });
    });
    resize.observe(target);
    return () => {
      resize.disconnect();
      plot.current?.destroy();
      plot.current = null;
    };
  }, [height]);

  useEffect(() => {
    plot.current?.setData([points.map(p => p[0]), points.map(p => p[1]), points.map(p => p[2])]);
  }, [points]);

  return <div className="chart" ref={el} />;
}
