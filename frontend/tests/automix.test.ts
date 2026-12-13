import { describe, expect, test } from 'vitest';
import { bandGains } from '@/features/player/automix/bands';
import { planMix, quietBlend } from '@/features/player/automix/planner';
import type { TrackAnalysis } from '@/features/player/automix/types';

function analysis(period = 0.5): TrackAnalysis {
    const bar = 4 * period;
    return {
        version: 2,
        start: 0,
        end: 60,
        valid_start: 2,
        valid_end: 58,
        beats: Array.from({ length: Math.floor(60 / period) }, (_, i) => ({
            time: i * period,
            probability: 0.99,
        })),
        downbeats: Array.from({ length: Math.floor(60 / bar) }, (_, i) => ({
            time: i * bar,
            probability: 0.99,
        })),
        anchors: [{ time: 52, novelty: 2 }],
        rms: Array.from({ length: 600 }, (_, i) => (i >= 520 ? 0.0005 : 0.2)),
        pulse: Array.from({ length: 600 }, () => 0.7),
        vocal_ratio: Array.from({ length: 600 }, () => 0),
    };
}

describe('AutoMix planner', () => {
    test('aligns beat-matched tracks across all modes', () => {
        const a = analysis(0.5);
        const b = analysis(0.52);

        for (const mode of ['conservative', 'standard', 'aggressive'] as const) {
            const plan = planMix(a, b, 0, mode);
            expect(plan).not.toBeNull();
            expect(plan!.duration).toBeGreaterThan(2);
            expect(plan!.handover).toBeGreaterThan(0);
            expect(plan!.handover).toBeLessThan(plan!.duration);
            expect(plan!.announce).toBeGreaterThan(0);
            expect(plan!.announce).toBeLessThan(plan!.duration);
            expect(plan!.band_knots.length).toBeGreaterThanOrEqual(2);
            expect(plan!.band_knots[0]).toEqual([0, 1, 1, 1, 0, 0, 0]);
            expect(plan!.band_knots.at(-1)).toEqual([plan!.duration, 0, 0, 0, 1, 1, 1]);
        }
    });

    test('conservative rejects half/double tempo mismatch when standard allows it', () => {
        const a = analysis(0.5); // 120 BPM
        a.rms.fill(0.2); // no trailing silence so quietBlend does not trigger
        const b = analysis(1.0); // 60 BPM
        expect(planMix(a, b, 0, 'conservative')).toBeNull();
        expect(planMix(a, b, 0, 'standard')).not.toBeNull();
    });

    test('conservative rejects overlapping vocals when aggressive permits it', () => {
        const a = analysis(0.5);
        a.rms.fill(0.2);
        const b = analysis(0.5);
        a.vocal_ratio.fill(0.5, 300, 520);
        b.vocal_ratio.fill(0.5, 0, 200);

        expect(planMix(a, b, 0, 'conservative')).toBeNull();
        expect(planMix(a, b, 0, 'aggressive')).not.toBeNull();
    });

    test('falls back to sweep crossfade when beat pulse is weak', () => {
        const a = analysis(0.5);
        const b = analysis(0.5);
        b.pulse.fill(0.2);

        const plan = planMix(a, b, 0, 'standard');
        expect(plan).not.toBeNull();
        expect(plan!.filter_knots.length).toBeGreaterThan(2);
    });

    test('quietBlend trims trailing/leading silence cleanly', () => {
        const a = analysis(0.5);
        const b = analysis(0.5);
        a.pulse.fill(0.05);
        b.pulse.fill(0.05);
        a.rms.fill(0.05, 490, 520);
        a.rms.fill(0.0001, 520, 600);
        b.rms.fill(0.0001, 0, 20);

        const plan = quietBlend(a, b, 0);
        expect(plan).not.toBeNull();
        expect(plan!.b_entry).toBeCloseTo(1.9, 1);
        expect(plan!.duration).toBeGreaterThan(0.1);
        expect(plan!.duration).toBeLessThanOrEqual(3);
    });

    test('bandGains interpolates smoothly between knots', () => {
        const knots: [number, number, number, number, number, number, number][] = [
            [0, 1, 1, 1, 0, 0, 0],
            [4, 0, 0, 0, 1, 1, 1],
        ];
        expect(bandGains(knots, 0)).toEqual([1, 1, 1, 0, 0, 0]);
        expect(bandGains(knots, 4)).toEqual([0, 0, 0, 1, 1, 1]);
        const mid = bandGains(knots, 2);
        expect(mid[0]).toBeCloseTo(0.5, 6);
        expect(mid[3]).toBeCloseTo(0.5, 6);
    });
});
