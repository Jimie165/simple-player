import type { MixPlan, TrackAnalysis } from '@/features/player/automix/types';

type Knot = MixPlan['band_knots'][number];
/** Maps along a clock; `from` 0 reads source at an output time, 1 the reverse. */
function along(clock: [number, number][], value: number, from: 0 | 1): number {
    const to = 1 - from;
    const i = clock.findIndex((point) => point[from] >= value);
    if (i === 0) return clock[0][to];
    if (i < 0) return clock.at(-1)![to];
    const p = clock[i - 1];
    const q = clock[i];
    return p[to] + ((value - p[from]) / (q[from] - p[from])) * (q[to] - p[to]);
}
const ramp = (time: number, from: number, to: number) =>
    to <= from ? Number(time >= to) : Math.min(1, Math.max(0, (time - from) / (to - from)));
/** The player's interpolation between knots. */
export function bandGains(knots: Knot[], time: number): number[] {
    const i = knots.findIndex(([t]) => t >= time);
    if (i === 0) return knots[0].slice(1);
    if (i < 0) return knots.at(-1)!.slice(1);
    const a = knots[i - 1];
    const b = knots[i];
    const x = (time - a[0]) / (b[0] - a[0]);
    const p = x * x * (3 - 2 * x);
    return a.slice(1).map((v, j) => v + (b[j + 1] - v) * p);
}
/** A's bass level once ducked. */
const DUCK = 0.35;
/** Share of A's bass taken out in the first beat of the duck. */
const EARLY = 0.35;
/** A quiet break followed by vocals needs less of B's percussion over A's ending. */
function vocalBreak(
    b: TrackAnalysis,
    clock: MixPlan['clock_b'],
    swap: number,
    period: number,
): { start: number; hold: number; gain: number } | null {
    const median = (xs: number[]) => [...xs].sort((a, bVal) => a - bVal)[xs.length >> 1];
    for (let source = along(clock, swap, 0); source < clock.at(-1)![1] - 0.4; source += 0.1) {
        const i = Math.floor((source - b.start) * 10);
        const beat = Math.round(period * 10);
        if (
            i < 2 * beat ||
            b.vocal_ratio[i] < 0.15 ||
            median(b.vocal_ratio.slice(i - 4, i)) >= 0.08 ||
            median(b.vocal_ratio.slice(i, i + 4)) < 0.15
        ) {
            continue;
        }
        const before = median(b.rms.slice(i - 2 * beat, i - beat));
        const quiet = Math.min(...b.rms.slice(i - beat, i));
        if (before <= 0 || quiet >= before * 0.25) continue;
        return {
            start: along(clock, source - period, 1),
            hold: along(clock, source + period, 1),
            gain: Math.max(0.5, Math.sqrt(quiet / before)),
        };
    }
    return null;
}
/**
 * Band envelopes around the handover, timed on B's beats as measured in Apple Music: A's bass
 * ducks from three beats before to one beat after it, B's bass rises over the two beats that
 * follow, and A's ducked bass, highs and body carry on to its end.
 */
export function bandKnots(b: TrackAnalysis, plan: MixPlan): Knot[] {
    const { duration: end, handover: swap, clock_b: clock } = plan;
    const at = along(clock, swap, 0);
    const gaps = b.beats
        .filter((beat) => beat.probability >= 0.5)
        .map((beat, i, beats) => beat.time - (beats[i - 1]?.time ?? -Infinity))
        .filter((gap) => gap >= 0.25 && gap <= 1.2)
        .sort((x, y) => x - y);
    const period = gaps[gaps.length >> 1];
    const beat = along(clock, at + period, 1) - swap;
    const pocket = plan.lead_body ? vocalBreak(b, clock, swap, period) : null;
    const drop = Math.min(end, swap + 3.5 * beat);
    const entry = Math.min(1, end * 0.1);
    const cut = end - entry;
    const mid = plan.lead_body ? 0.22 : 0.1;
    const gains = (t: number): number[] => {
        const body = 1 - ramp(t, cut, end);
        const enter = ramp(t, 0, entry);
        const exchange = ramp(t, swap - 3 * beat, swap - beat);
        const high = plan.lead_beat ? 0.6 + 0.4 * ramp(t, entry, 0.4 * swap) : 0.6;
        return [
            (1 -
                EARLY * ramp(t, swap - 3 * beat, swap - 2 * beat) -
                (1 - EARLY - DUCK) * ramp(t, swap - 2 * beat, swap + beat)) *
                body,
            body,
            body,
            ramp(t, drop - 2 * beat, drop),
            mid * enter + (1 - mid) * exchange,
            (high * enter + (1 - high) * exchange) *
                (pocket
                    ? 1 -
                      (1 - pocket.gain) *
                          ramp(t, pocket.start - beat, pocket.start) *
                          (1 - ramp(t, pocket.hold, end))
                    : 1),
        ];
    };
    const times = [
        entry,
        0.4 * swap,
        swap - 3 * beat,
        swap - 2 * beat,
        swap - beat,
        swap + beat,
        drop - 2 * beat,
        drop,
        cut,
        ...(pocket ? [pocket.start - beat, pocket.start, pocket.hold] : []),
    ]
        .filter((t) => t > 0.01 && t < end - 0.01)
        .sort((x, y) => x - y)
        .filter((t, i, sorted) => !i || t - sorted[i - 1] > 0.01);
    return [
        [0, 1, 1, 1, 0, 0, 0],
        ...times.map((t) => [t, ...gains(t)] as Knot),
        [end, 0, 0, 0, 1, 1, 1],
    ];
}
