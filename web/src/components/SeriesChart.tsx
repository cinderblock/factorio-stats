import { useEffect, useRef } from 'react';
import uPlot from 'uplot';
import 'uplot/dist/uPlot.min.css';
import type { Point } from '../api.ts';
import { amount, duration } from '../format.ts';

const PRODUCED = '#ffa200';
const CONSUMED = '#4aa3df';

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
          stroke: '#aaa',
          grid: { stroke: '#ffffff12' },
          ticks: { stroke: '#ffffff20' },
          values: (_, ticks) => ticks.map(t => duration(t)),
        },
        {
          stroke: '#aaa',
          grid: { stroke: '#ffffff12' },
          ticks: { stroke: '#ffffff20' },
          values: (_, ticks) => ticks.map(t => amount(t)),
          size: 56,
        },
      ],
      series: [
        { label: 'Game time', value: (_, v) => (v == null ? '' : duration(v)) },
        {
          label: 'Produced /min',
          stroke: PRODUCED,
          fill: PRODUCED + '22',
          width: 1.5,
          value: (_, v) => (v == null ? '' : amount(v)),
        },
        { label: 'Consumed /min', stroke: CONSUMED, width: 1.5, value: (_, v) => (v == null ? '' : amount(v)) },
      ],
    };
    plot.current = new uPlot(opts, [[], [], []], target);
    const resize = new ResizeObserver(() => plot.current?.setSize({ width: target.clientWidth, height }));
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
