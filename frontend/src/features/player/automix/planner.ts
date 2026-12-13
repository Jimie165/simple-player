import type { AutoMixMode, MixPlan, TrackAnalysis } from '@/features/player/automix/types';
import { bandGains, bandKnots } from '@/features/player/automix/bands';
function envelope(track: TrackAnalysis, field: 'rms' | 'vocal_ratio', time: number): number {
  const index = Math.floor((time - track.start) * 10);
  if (index < 0 || index >= track[field].length) throw new Error('分析覆盖不足');
  return track[field][index];
}
/** Median level over the analysis window. */
function level(
  track: TrackAnalysis,
  from: number,
  to: number,
  field: 'rms' | 'vocal_ratio' = 'rms',
): number {
  const values: number[] = [];
  for (let time = Math.max(from, track.start); time < Math.min(to, track.end); time += 0.1)
    values.push(envelope(track, field, time));
  values.sort((x, y) => x - y);
  return values[values.length >> 1] ?? 0;
}
function incomingGain(a: TrackAnalysis, aStart: number, b: TrackAnalysis, bStart: number) {
  const levelA = level(a, aStart, aStart + 3),
    levelB = level(b, bStart, bStart + 3);
  // Never boost: quiet intros are intentional.
  return levelA < 0.001 || levelB < 0.001
    ? 1
    : Math.max(10 ** (-6 / 20), Math.min(1, levelA / levelB));
}
function regress(points: { n: number; time: number }[]) {
  const meanN = points.reduce((sum, p) => sum + p.n, 0) / points.length;
  const meanT = points.reduce((sum, p) => sum + p.time, 0) / points.length;
  let numerator = 0,
    denominator = 0;
  for (const p of points) {
    numerator += (p.n - meanN) * (p.time - meanT);
    denominator += (p.n - meanN) ** 2;
  }
  const period = numerator / denominator;
  return { period, origin: meanT - meanN * period };
}
/** Fit a beat grid with at least 75% coverage and at most 40 ms residuals. */
function fit(track: TrackAnalysis, start: number, end: number) {
  // A song's own start is not an analysis edge.
  if (start < (track.start === 0 ? 0 : track.valid_start) || end > track.valid_end) return null;
  const window = track.beats.filter((beat) => beat.time >= start - 0.04 && beat.time <= end + 0.04);
  const trusted = window.filter((beat) => beat.probability >= 0.5);
  if (trusted.length < 8 || window[0] !== trusted[0] || Math.abs(trusted[0].time - start) > 0.04)
    return null;
  const gaps = trusted.slice(1).map((beat, i) => beat.time - trusted[i].time);
  const estimate = [...gaps].sort((x, y) => x - y)[gaps.length >> 1];
  if (estimate < 0.25 || estimate > 1.2) return null;
  // Number from the previous beat so drift cannot misnumber.
  let points = [{ n: 0, time: trusted[0].time, probability: trusted[0].probability }];
  for (const beat of trusted.slice(1)) {
    const last = points.at(-1)!,
      step = Math.round((beat.time - last.time) / estimate);
    if (step >= 1 && Math.abs(beat.time - last.time - step * estimate) <= estimate / 4)
      points.push({ n: last.n + step, time: beat.time, probability: beat.probability });
  }
  let grid = regress(points);
  points = points.filter((p) => Math.abs(p.time - (grid.origin + p.n * grid.period)) <= 0.04);
  if (points.length < 8) return null;
  grid = regress(points);
  const errors = points.map((p) => Math.abs(p.time - (grid.origin + p.n * grid.period)));
  if (
    grid.period < 0.25 ||
    grid.period > 1.2 ||
    // Decks are anchored on the grid, not on the detection.
    Math.abs(grid.origin - start) > 0.06 ||
    Math.max(...errors) > 0.04 ||
    points.length / (points.at(-1)!.n + 1) < 0.75 ||
    end - points.at(-1)!.time > 2 * grid.period ||
    points.reduce((sum, p) => sum + p.probability, 0) / points.length < 0.75
  )
    return null;
  return {
    ...grid,
    error: Math.sqrt(errors.reduce((sum, e) => sum + e * e, 0) / errors.length),
  };
}
const downbeats = (track: TrackAnalysis) =>
  track.downbeats.filter((beat) => beat.probability >= 0.5).map((beat) => beat.time);
const SILENCE = 10 ** (-40 / 20),
  FADING = 10 ** (-6 / 20);
const MIN_BLEND = 1,
  MAX_BLEND = 12;
function loudness(track: TrackAnalysis): number {
  const sorted = [...track.rms].sort((x, y) => x - y);
  return sorted[Math.floor(sorted.length * 0.9)];
}
/** Where A's sound ends, and for how many seconds before that it fades from -6 dB. */
function ending(a: TrackAnalysis): { end: number; fade: number } | null {
  const loudA = loudness(a);
  if (loudA <= 0) return null;
  let last = a.rms.length - 1;
  while (last >= 0 && a.rms[last] < loudA * SILENCE) last--;
  if (last < 0) return null;
  let fade = last;
  const peak = (i: number) => Math.max(...a.rms.slice(Math.max(0, i - 5), i + 6));
  while (fade > 0 && peak(fade) < loudA * FADING) fade--;
  return { end: a.start + (last + 1) / 10, fade: (last + 1 - fade) / 10 };
}
/** Where B's first sound starts. */
function opening(b: TrackAnalysis): number | null {
  const loudB = loudness(b);
  const first = b.rms.findIndex((value) => value >= loudB * SILENCE);
  return loudB > 0 && first >= 0 ? b.start + first / 10 : null;
}
/** Native-speed blend over A's fade-out, skipping B's leading silence. */
function blend(a: TrackAnalysis, b: TrackAnalysis, position: number): MixPlan | null {
  const tail = ending(a),
    bStart = opening(b);
  if (!tail || bStart === null) return null;
  const { end } = tail;
  const natural = Math.min(MAX_BLEND, Math.max(MIN_BLEND, tail.fade));
  const aStart = Math.max(end - natural, a.start, position + 4);
  const duration = end - aStart;
  if (duration < MIN_BLEND || bStart + duration > b.end) return null;
  return {
    a_start: aStart,
    b_entry: bStart,
    duration,
    handover: duration * 0.25,
    announce: duration * 0.25,
    clock_a: [
      [0, aStart],
      [duration, end],
    ],
    clock_b: [
      [0, bStart],
      [duration, bStart + duration],
    ],
    incoming_gain: 1,
    grid_error_ms: 0,
    lead_beat: false,
    lead_body: false,
    band_knots: [],
    filter_knots: [],
  };
}
/** Filter sweeps as measured in Apple Music; cutoffs at which a filter is fully open. */
const OPEN_LOW = 22000,
  OPEN_HIGH = 10;
/**
 * The filter crossfade spans whole bars of A ending on a downbeat, as many as come closest to
 * `SWEEP_TARGET` s (Apple Music's were six bars, 14-15 s, at 94-103 BPM), between `MIN_BARS` and
 * `MAX_BARS` and within `MIN_SWEEP`-`MAX_SWEEP` s; `SWEEP` s up to A's end where its bars are not
 * steady. A fading out on its own for `SWEEP_FADE` s or more keeps that fade instead.
 */
const SWEEP_TARGET = 14.5,
  MIN_BARS = 4,
  MAX_BARS = 10,
  MIN_SWEEP = 10,
  MAX_SWEEP = 18,
  SWEEP = 14,
  SWEEP_FADE = 4,
  /** The longest part of A after its last downbeat that the crossfade may leave out. */
  SWEEP_CUT = 4;
/** Where the crossfade leaves A and how long it lasts: on A's bars when they are steady. */
function sweepSpan(
  a: TrackAnalysis,
  end: number,
  mode: AutoMixMode,
): { exit: number; length: number } {
  const bars = downbeats(a).filter((time) => time <= end - 1);
  const gaps = bars.slice(1).map((time, i) => time - bars[i]);
  const bar = [...gaps].sort((x, y) => x - y)[gaps.length >> 1];
  const count = bar
    ? Math.min(MAX_BARS, Math.max(MIN_BARS, Math.round(SWEEP_TARGET / bar)))
    : MIN_BARS;
  const exit = bars.at(-1),
    from = bars.at(-1 - count);
  if (
    exit !== undefined &&
    from !== undefined &&
    end - exit <= SWEEP_CUT &&
    exit - from >= MIN_SWEEP &&
    exit - from <= MAX_SWEEP &&
    (mode === 'aggressive' || sungSeconds(a, exit, end) <= POLICIES[mode].skippedVoice) &&
    fit(a, from, exit)
  )
    return { exit, length: exit - from };
  return { exit: end, length: SWEEP };
}
/**
 * The crossfade Apple Music uses when it does not exchange on the beat: a low-pass on A falls from
 * 16 kHz to 200 Hz, slowly at first and faster towards the bottom (octaves fallen grow as
 * time^1.6), ending on a downbeat near A's end; B plays only above 3 kHz for the first half and then
 * opens downwards until whole. A keeps its bass to the exit and B's bass joins two seconds before.
 * B starts from its first sound.
 */
function sweep(
  a: TrackAnalysis,
  b: TrackAnalysis,
  position: number,
  mode: AutoMixMode,
): MixPlan | null {
  const tail = ending(a),
    bStart = opening(b);
  if (!tail || bStart === null || tail.fade >= SWEEP_FADE) return null;
  const { exit: end, length: d } = sweepSpan(a, tail.end, mode),
    aStart = end - d;
  if (aStart < Math.max(a.start, position + 4) || bStart + d > b.end) return null;
  const lowpass = (t: number) => 16000 * (200 / 16000) ** ((t / d) ** 1.6),
    highpass = (t: number) => 3000 * (20 / 3000) ** Math.min(1, Math.max(0, (t / d - 0.5) / 0.45));
  return {
    a_start: aStart,
    b_entry: bStart,
    duration: d,
    handover: d - 1,
    // Apple Music's now-playing switches about a third of the way in, as B becomes audible.
    announce: d * SWEEP_ANNOUNCE,
    clock_a: [
      [0, aStart],
      [d, end],
    ],
    clock_b: [
      [0, bStart],
      [d, bStart + d],
    ],
    incoming_gain: incomingGain(a, aStart, b, bStart),
    grid_error_ms: 0,
    lead_beat: false,
    lead_body: false,
    band_knots: [
      [0, 1, 1, 1, 0, 0, 0],
      [0.5, 1, 1, 1, 0, 1, 1],
      [d - 2, 1, 1, 1, 0, 1, 1],
      [d - 1, 1, 1, 1, 1, 1, 1],
      [d - 0.5, 1, 1, 1, 1, 1, 1],
      [d, 0, 0, 0, 1, 1, 1],
    ],
    // Knots every second follow both curves closely; the player glides in octaves between them.
    filter_knots: [...Array.from({ length: Math.ceil(d - 0.01) }, (_, t) => t), d].map((t) => [
      t,
      lowpass(t),
      t === d ? OPEN_HIGH : highpass(t),
    ]),
  };
}
/**
 * Around a beat-matched handover, as in Apple Music, a low-pass takes A's highs first and its body
 * last: from `EXCHANGE_LEAD` s before the bass handover down to `EXCHANGE_FLOOR` Hz as A ends. B is
 * shaped by its band envelope alone, its highs and mids arriving together and its bass at the
 * handover.
 */
const EXCHANGE_FLOOR = 600,
  EXCHANGE_LEAD = 1;
/**
 * When Apple Music's now-playing switches: two of B's beats before a beat-matched bass handover,
 * and `SWEEP_ANNOUNCE` of the way into a filter crossfade.
 */
/**
 * Median pulse B needs from its entry to the handover for a beat-matched exchange. Apple Music
 * exchanged into openings at 0.42-0.77 and crossfaded into ones at 0.28-0.34, even at equal tempo.
 */
const MIN_PULSE = 0.38;
/** Whether B opens on a beat clear enough to play under A, as Apple Music requires to exchange. */
function steadyBeat(b: TrackAnalysis, plan: MixPlan): boolean {
  const handoverB = plan.clock_b.find(([time]) => time >= plan.handover)![1];
  const lead = [...b.pulse
    .slice(
      Math.max(0, Math.floor((plan.b_entry - b.start) * 10)),
      Math.ceil((handoverB - b.start) * 10),
    )]
    .sort((x, y) => x - y);
  return lead.length > 0 && lead[lead.length >> 1] >= MIN_PULSE;
}
const ANNOUNCE_BEATS = 2,
  SWEEP_ANNOUNCE = 0.3;
/** Output time `count` of B's beats before the handover. */
function beatsBefore(b: TrackAnalysis, plan: MixPlan, count: number): number {
  const gaps = b.beats
    .filter((beat) => beat.probability >= 0.5)
    .map((beat, i, beats) => beat.time - (beats[i - 1]?.time ?? -Infinity))
    .filter((gap) => gap >= 0.25 && gap <= 1.2)
    .sort((x, y) => x - y);
  const handoverB = plan.clock_b.find(([time]) => time >= plan.handover)![1];
  const target = handoverB - count * gaps[gaps.length >> 1];
  return Math.max(plan.clock_b.find(([, source]) => source >= target)![0], plan.handover / 2);
}
function tailSweep(plan: MixPlan): MixPlan['filter_knots'] {
  const start = plan.handover - EXCHANGE_LEAD;
  return [
    [0, OPEN_LOW, OPEN_HIGH],
    ...(start > 0.01 ? [[start, OPEN_LOW, OPEN_HIGH] as [number, number, number]] : []),
    [plan.duration, EXCHANGE_FLOOR, OPEN_HIGH],
  ];
}
/** Levels relative to the loud part of each window. */
const PLAYING = 10 ** (-12 / 20),
  FULL = 10 ** (-6 / 20);
/** Takeover and tail lengths in bars. */
const TAKEOVER_BARS = 6,
  TAIL_BARS = 2;
/** Bars B plays under A, longest first. */
const LEADS = [TAKEOVER_BARS, 4, 2];
const MAX_STRETCH = 0.18;
/** Share of the tempo change made during the lead; the rest comes over a bar, or 2 s at least. */
const LEAD_GLIDE = 0.3,
  GLIDE_BEATS = 4,
  GLIDE_SECONDS = 2;
const smoothstep = (value: number) => {
  const p = Math.min(1, Math.max(0, value));
  return p * p * (3 - 2 * p);
};
/** Grid error above which B's drums stay out from under A. */
const MAX_LEAD_ERROR_MS = 15;
function sings(track: TrackAnalysis, from: number, to: number): boolean {
  return sungSeconds(track, from, to) > 0;
}
function sungSeconds(track: TrackAnalysis, from: number, to: number): number {
  const sung = lines(track);
  let seconds = 0;
  for (let time = from; time < to - 1e-6; time += 0.1)
    if (singsAt(track, sung, time)) seconds += Math.min(0.1, to - time);
  return seconds;
}
/** Per 100 ms, whether a line is sung; vocal detections shorter than `MIN_LINE` s are noise. */
const MIN_LINE = 0.3;
function lines(track: TrackAnalysis): boolean[] {
  const sung = track.vocal_ratio.map((value) => value >= VOICE);
  for (let i = 0; i < sung.length;) {
    let j = i;
    while (j < sung.length && sung[j] === sung[i]) j++;
    if (sung[i] && j - i < MIN_LINE * 10 - 1e-6) sung.fill(false, i, j);
    i = j;
  }
  return sung;
}
function singsAt(track: TrackAnalysis, sung: boolean[], time: number): boolean {
  const index = Math.floor((time - track.start) * 10);
  if (index < 0 || index >= sung.length) throw new Error('分析覆盖不足');
  return sung[index];
}
const SILENT_VOICE = 0.08,
  VOICE = 0.15,
  VOICE_BARS = 2;
const RING = 10 ** (-24 / 20),
  MAX_RING = 3;
/** Find A's final hit and non-vocal tail. */
function finalHit(a: TrackAnalysis): { hit: number; exit: number } | null {
  const loud = loudness(a);
  let last = a.rms.length - 1;
  while (last >= 0 && a.rms[last] < loud * FULL) last--;
  const end = a.start + (last + 1) / 10;
  const beat = [...a.beats]
    .reverse()
    .find(
      (b) => b.probability >= 0.5 && b.time <= end + 0.15 && b.time >= end - 1,
    );
  if (!beat || beat.time > a.valid_end) return null;
  let ring = last + 1;
  while (ring < a.rms.length && a.rms[ring] >= loud * RING) ring++;
  const exit = Math.min(Math.max(a.start + ring / 10, beat.time + 0.1), beat.time + MAX_RING);
  return level(a, beat.time, exit, 'vocal_ratio') < SILENT_VOICE ? { hit: beat.time, exit } : null;
}
/** Strongest boundary in A's last 12 seconds of sound. */
function exitPoint(a: TrackAnalysis): number | null {
  const loud = loudness(a);
  let last = a.rms.length - 1;
  while (last >= 0 && a.rms[last] < loud * SILENCE) last--;
  const end = a.start + (last + 1) / 10;
  const candidates = a.anchors.filter(
    (anchor) =>
      anchor.time >= end - 12 &&
      anchor.time <= a.valid_end &&
      level(a, anchor.time - 2, anchor.time) >= loud * PLAYING,
  );
  return candidates.length
    ? candidates.reduce((best, anchor) => (anchor.novelty > best.novelty ? anchor : best)).time
    : null;
}
/** Align A's final hit or cadence with B's takeover, preserving vocal lines. */
function exchange(
  a: TrackAnalysis,
  b: TrackAnalysis,
  position: number,
  mode: AutoMixMode,
): MixPlan | null {
  const exit = exitPoint(a);
  if (exit === null) return null;
  const loudB = loudness(b);
  const first = b.rms.findIndex((value) => value >= loudB * SILENCE);
  if (first < 0) return null;
  const barsB = downbeats(b).filter((time) => time >= b.start + first / 10 - 0.1);
  const barsA = downbeats(a).filter((time) => time < exit);
  let swapIndex = -1;
  for (let i = barsA.length - 1; i >= 0; i--) {
    if (barsA[i] <= exit - 1.5) {
      swapIndex = i - (TAIL_BARS - 1);
      break;
    }
  }
  if (swapIndex < 0 || barsB.length <= TAKEOVER_BARS) return null;
  let takeover = TAKEOVER_BARS;
  while (
    takeover < barsB.length - 1 &&
    level(b, barsB[takeover], barsB[takeover] + 2) < loudB * FULL
  )
    takeover++;
  if (level(b, barsB[takeover], barsB[takeover] + 2) < loudB * FULL) takeover = TAKEOVER_BARS;
  // Prefer B's vocal entry for the final-hit landing.
  const voice = barsB.findIndex(
    (time, i) =>
      i > takeover &&
      i <= takeover + VOICE_BARS &&
      time + 2 <= b.end &&
      level(b, time - 2, time, 'vocal_ratio') < SILENT_VOICE &&
      level(b, time, time + 2, 'vocal_ratio') >= VOICE,
  );
  const swaps = voice < 0 ? [takeover] : [voice, takeover];
  // Long intros use a cadence handover.
  const end = takeover <= TAKEOVER_BARS + VOICE_BARS ? finalHit(a) : null;
  // Prefer the final-hit landing, then longer leads.
  for (const hitAligned of end ? [true, false] : [false])
    for (const swap of hitAligned ? swaps : [takeover])
      for (const lead of LEADS) {
        const shifted = lead + swap - takeover;
        const multiples = POLICIES[mode].tempoMultiples;
        const plan = hitAligned
          ? landed(
              a,
              b,
              end!,
              barsB[swap - shifted],
              barsB[swap],
              barsB[swap - 1],
              position,
              multiples,
            )
          : matched(
              a,
              b,
              barsA[swapIndex - shifted],
              barsA[swapIndex],
              exit,
              barsB[swap - shifted],
              barsB[swap],
              position,
              multiples,
            );
        if (plan && steadyBeat(b, plan)) {
          const shaped: MixPlan = {
            ...plan,
            announce: beatsBefore(b, plan, ANNOUNCE_BEATS),
            band_knots: bandKnots(b, plan),
            filter_knots: tailSweep(plan),
          };
          if (allows(a, b, shaped, mode)) return shaped;
        }
      }
  return null;
}
/** A's final hit on B's `take` bar, bass swapped a beat before `swapB`. */
function landed(
  a: TrackAnalysis,
  b: TrackAnalysis,
  end: { hit: number; exit: number },
  bStart: number,
  take: number,
  swapB: number,
  position: number,
  multiples: readonly number[],
): MixPlan | null {
  const probe = fit(b, bStart, take);
  if (!probe) return null;
  const beatsA = a.beats.filter((beat) => beat.probability >= 0.5 && beat.time <= end.hit + 0.04);
  const nearest = (time: number) =>
    beatsA.reduce((best, beat) =>
      Math.abs(beat.time - time) < Math.abs(best.time - time) ? beat : best,
    ).time;
  for (const multiple of multiples) {
    const span = take - bStart,
      count = Math.round(span / (probe.period * multiple));
    // Guess from B's span, then refine with A's own grid.
    let aStart = nearest(end.hit - span);
    const grid = fit(a, aStart, end.hit);
    if (!grid) continue;
    aStart = nearest(end.hit - count * grid.period);
    const plan = matched(a, b, aStart, end.hit, end.exit, bStart, take, position, multiples);
    if (!plan) continue;
    const hitTime = plan.clock_a.find(([, source]) => source >= end.hit)![0];
    const landing = plan.clock_b.find(([time]) => time >= hitTime)![1];
    if (Math.abs(landing - take) > 0.05) continue;
    const bass = swapB - probe.period;
    return { ...plan, handover: plan.clock_b.find(([, source]) => source >= bass)![0] };
  }
  return null;
}
/** Generate shared-phase source clocks from A's tempo to B's. */
function matched(
  a: TrackAnalysis,
  b: TrackAnalysis,
  aStart: number | undefined,
  swapA: number,
  exit: number,
  bStart: number,
  swapB: number,
  position: number,
  multiples: readonly number[],
): MixPlan | null {
  if (aStart === undefined || aStart < position + 4) return null;
  // Exclude A's potentially irregular tail from the alignment fit.
  const gridA = fit(a, aStart, swapA),
    probe = fit(b, bStart, swapB);
  if (!gridA || !probe) return null;
  for (const multiple of multiples) {
    const ratio = (probe.period * multiple) / gridA.period;
    if (Math.abs(ratio - 1) > MAX_STRETCH || Math.abs(1 / ratio - 1) > MAX_STRETCH) continue;
    const gridB = fit(b, bStart, bStart + (exit - aStart) * ratio);
    if (!gridB) continue;
    const shared = gridB.period * multiple;
    // The longer window can settle on another tempo reading (half or double); recheck with it.
    const stretch = shared / gridA.period;
    if (Math.abs(stretch - 1) > MAX_STRETCH || Math.abs(1 / stretch - 1) > MAX_STRETCH) continue;
    // Start on the fitted grids, never before a song begins.
    const startA = gridA.origin,
      startB = Math.max(0, gridB.origin);
    // Counted in shared beats: A's tempo holds for the lead, drifting a little towards B's, and
    // the rest of the change comes in the bar before `swapA`, as in Apple Music; A's tail then
    // plays at B's tempo.
    const total = (exit - startA) / gridA.period,
      anchor = (swapA - startA) / gridA.period,
      late = Math.max(0, anchor - Math.max(GLIDE_BEATS, GLIDE_SECONDS / gridA.period));
    // A lead shorter than that ramp glides the whole way from A's tempo.
    const held = late > 0 ? LEAD_GLIDE : 0;
    const glide = (beats: number) =>
      beats < late
        ? (LEAD_GLIDE * beats) / late
        : held + (1 - held) * smoothstep((beats - late) / (anchor - late));
    const steps = Math.max(64, Math.ceil((exit - startA) / 0.04));
    const clockA: [number, number][] = [[0, startA]],
      clockB: [number, number][] = [[0, startB]];
    let time = 0;
    for (let i = 1; i <= steps; i++) {
      const beats = (total * i) / steps,
        middle = beats - total / steps / 2;
      time += (gridA.period + (shared - gridA.period) * glide(middle)) * (total / steps);
      clockA.push([time, startA + gridA.period * beats]);
      clockB.push([time, startB + shared * beats]);
    }
    const duration = time;
    const error = Math.max(gridA.error, gridB.error) * 1000;
    // Looser grids would make B's kick flam.
    const beat = error <= MAX_LEAD_ERROR_MS;
    const handover = clockA.find(([, source]) => source >= swapA)![0];
    return {
      a_start: startA,
      b_entry: startB,
      duration,
      handover,
      announce: handover,
      clock_a: clockA,
      clock_b: clockB,
      incoming_gain: incomingGain(a, startA, b, startB),
      grid_error_ms: error,
      lead_beat: beat,
      lead_body: beat && !sings(b, bStart, swapB),
      band_knots: [],
      filter_knots: [],
    };
  }
  return null;
}

/**
 * Modes differ in the vocal seconds a transition may leave out, make inaudible or overlap.
 * Conservative also mixes only where the analysis gives every reason to expect a clean result:
 * deck speed within `stretch`, a transition's two beats within `tempoGap` of each other, the
 * overlapping parts within `levelRatio` in level, at most `cut` s left out of A's tail or B's
 * opening, beats matched within `gridError` ms, and a sweep only between two steady beats that
 * leaves A at its end or a cadence. Only conservative refuses to pair a beat with half or double
 * another, `tempoMultiples` listing the beat ratios each mode will align.
 */
const POLICIES = {
  conservative: {
    skippedVoice: 0,
    maskedVoice: 0.5,
    overlapVoice: 0,
    stretch: 0.1,
    tempoGap: 0.18,
    levelRatio: 8,
    cut: 8,
    gridError: 15,
    steadySweep: true,
    tempoMultiples: [1],
  },
  standard: {
    skippedVoice: 0.5,
    maskedVoice: 2,
    overlapVoice: 1,
    stretch: MAX_STRETCH,
    tempoGap: Infinity,
    levelRatio: 16,
    cut: Infinity,
    gridError: Infinity,
    steadySweep: false,
    tempoMultiples: [1, 2, 0.5],
  },
  aggressive: {
    skippedVoice: Infinity,
    maskedVoice: Infinity,
    overlapVoice: Infinity,
    stretch: MAX_STRETCH,
    tempoGap: Infinity,
    levelRatio: 16,
    cut: Infinity,
    gridError: Infinity,
    steadySweep: false,
    tempoMultiples: [1, 2, 0.5],
  },
} as const;
/** Minimum median pulse of both songs over a sweep that conservative trusts. */
const SWEEP_PULSE = 0.25;
/**
 * Whether a sweep runs between two beats the analysis is sure of, clear and on a steady grid, and
 * leaves A at its end or at a cadence.
 */
function steadySweep(a: TrackAnalysis, b: TrackAnalysis, plan: MixPlan): boolean {
  const pulse = (track: TrackAnalysis, from: number, to: number) => {
    const values = [...track.pulse
      .slice(Math.floor((from - track.start) * 10), Math.ceil((to - track.start) * 10))]
      .sort((x, y) => x - y);
    return values[values.length >> 1] ?? 0;
  };
  const steady = (track: TrackAnalysis, from: number, to: number) => {
    const beats = track.beats.filter(
      ({ time, probability }) =>
        time >= from && time <= Math.min(to, track.valid_end) && probability >= 0.5,
    );
    return beats.length >= 8 && fit(track, beats[0].time, beats.at(-1)!.time) !== null;
  };
  const endA = plan.clock_a.at(-1)![1],
    endB = plan.clock_b.at(-1)![1];
  return (
    pulse(a, plan.a_start, endA) >= SWEEP_PULSE &&
    pulse(b, plan.b_entry, endB) >= SWEEP_PULSE &&
    steady(a, plan.a_start, endA) &&
    steady(b, plan.b_entry, endB) &&
    (ending(a)!.end - endA <= 0.2 || a.anchors.some(({ time }) => Math.abs(time - endA) <= 0.5))
  );
}
/** Median reliable beat period over a stretch, if it has enough beats to tell. */
function beatPeriod(track: TrackAnalysis, from: number, to: number): number | null {
  const beats = track.beats.filter(
    ({ time, probability }) => probability >= 0.5 && time >= from && time <= to,
  );
  const gaps = beats
    .slice(1)
    .map((beat, i) => beat.time - beats[i].time)
    .filter((gap) => gap >= 0.25 && gap <= 1.2)
    .sort((x, y) => x - y);
  return gaps.length >= 8 ? gaps[gaps.length >> 1] : null;
}
/**
 * Whether a transition's two beats are within `gap` of each other in tempo, measured the same
 * either way and at any of `multiples`, and each the same way within the tempo of its whole
 * analysed part, since a short stretch can read half or double the beat the rest keeps. Without
 * a clear beat on either side there is nothing to clash.
 */
function tempoFits(
  a: TrackAnalysis,
  b: TrackAnalysis,
  plan: MixPlan,
  gap: number,
  multiples: readonly number[],
): boolean {
  const pa = beatPeriod(a, plan.a_start, plan.clock_a.at(-1)![1]),
    pb = beatPeriod(b, plan.b_entry, plan.clock_b.at(-1)![1]);
  if (pa === null || pb === null) return true;
  const fits = (x: number, y: number | null) =>
    y === null ||
    multiples.some((multiple) => {
      const ratio = x / (y * multiple);
      return Math.max(Math.abs(ratio - 1), Math.abs(1 / ratio - 1)) <= gap + 1e-6;
    });
  return (
    fits(pa, pb) &&
    fits(pa, beatPeriod(a, a.start, a.end)) &&
    fits(pb, beatPeriod(b, b.start, b.end))
  );
}
function sourceAt(clock: MixPlan['clock_a'], time: number): number {
  const i = clock.findIndex(([t]) => t >= time);
  if (i === 0) return clock[0][1];
  if (i < 0) return clock.at(-1)![1];
  const a = clock[i - 1],
    b = clock[i];
  return a[1] + ((b[1] - a[1]) * (time - a[0])) / (b[0] - a[0]);
}
function allows(a: TrackAnalysis, b: TrackAnalysis, plan: MixPlan, mode: AutoMixMode): boolean {
  const limits = POLICIES[mode],
    end = ending(a),
    first = opening(b);
  if (!end || first === null) return false;
  const aEnd = plan.clock_a.at(-1)![1];
  const skipped = sungSeconds(a, aEnd, end.end) + sungSeconds(b, first, plan.b_entry);
  if (skipped > limits.skippedVoice) return false;
  if (end.end - aEnd > limits.cut + 1e-6 || plan.b_entry - first > limits.cut + 1e-6) return false;
  if (plan.grid_error_ms > limits.gridError + 1e-6) return false;
  // The clock generator already keeps deck speed within `MAX_STRETCH`.
  if (limits.stretch < MAX_STRETCH)
    for (const clock of [plan.clock_a, plan.clock_b])
      for (let i = 1; i < clock.length; i++) {
        const rate = (clock[i][1] - clock[i - 1][1]) / (clock[i][0] - clock[i - 1][0]);
        if (Math.max(Math.abs(rate - 1), Math.abs(1 / rate - 1)) > limits.stretch + 1e-6)
          return false;
      }
  const la = level(a, plan.a_start, aEnd),
    lb = level(b, plan.b_entry, plan.clock_b.at(-1)![1]);
  if (Math.min(la, lb) <= 0 || Math.max(la, lb) / Math.min(la, lb) > limits.levelRatio)
    return false;
  if (mode === 'aggressive') return true;
  const sungA = lines(a),
    sungB = lines(b);
  let masked = 0,
    overlap = 0;
  for (let t = 0; t < plan.duration - 1e-6; t += 0.1) {
    const va = singsAt(a, sungA, sourceAt(plan.clock_a, t)),
      vb = singsAt(b, sungB, sourceAt(plan.clock_b, t));
    const angle = (t / plan.duration) * (Math.PI / 2);
    const gains = plan.band_knots.length ? bandGains(plan.band_knots, t) : [];
    const outgoing = gains[1] ?? Math.cos(angle),
      incoming = gains[4] ?? Math.sin(angle);
    const knots = plan.filter_knots;
    let low = OPEN_LOW,
      high = OPEN_HIGH;
    if (knots.length) {
      const i = knots.findIndex(([time]) => time >= t);
      const q = knots[i < 0 ? knots.length - 1 : i],
        p = knots[Math.max(0, i - 1)];
      const f = q[0] === p[0] ? 0 : (t - p[0]) / (q[0] - p[0]);
      low = p[1] * (q[1] / p[1]) ** f;
      high = p[2] * (q[2] / p[2]) ** f;
    }
    // A vocal counts as lost only once its words cannot be made out: A's formants filtered away,
    // B left with its sibilance, or either band turned down to about -14 dB.
    if ((va && (outgoing < 0.2 || low < 500)) || (vb && (incoming < 0.2 || high > 2000)))
      masked += 0.1;
    if (va && vb && outgoing > 0.25 && incoming > 0.25 && low > 500 && high < 1500) overlap += 0.1;
  }
  return masked <= limits.maskedVoice + 1e-6 && overlap <= limits.overlapVoice + 1e-6;
}
/** Fade A's declining tail independently of B's intro, removing silent waiting on either side. */
export function quietBlend(a: TrackAnalysis, b: TrackAnalysis, position: number): MixPlan | null {
  const levelA = loudness(a),
    levelB = loudness(b);
  if (levelA <= 0 || levelB <= 0) return null;
  const quietA = levelA * 10 ** (-30 / 20),
    quietB = levelB * 10 ** (-30 / 20);
  let end = a.rms.length;
  while (end > 0 && a.rms[end - 1] <= quietA && a.vocal_ratio[end - 1] < SILENT_VOICE) end--;
  if (end === 0) return null;
  // Without a silent ending, require the final sound to have already dropped at least 12 dB.
  if (end === a.rms.length && a.rms[end - 1] > levelA * 10 ** (-12 / 20)) return null;
  let tail = end;
  const limit = Math.max(0, end - 30);
  while (
    tail > limit &&
    a.rms[tail - 1] <= levelA * FADING &&
    a.vocal_ratio[tail - 1] < SILENT_VOICE
  )
    tail--;
  // An abrupt ending has no declining shoulder; use only a short piece of its quiet tail.
  if (tail === end) {
    if (end === a.rms.length) return null;
    end = Math.min(a.rms.length, end + 3);
  }
  const first = b.rms.findIndex((value, i) => value > quietB || b.vocal_ratio[i] >= SILENT_VOICE);
  if (first < 0) return null;
  const entry = b.start + Math.max(0, first - 1) / 10;
  const duration = Math.min(3, (end - tail) / 10, b.end - entry);
  const cue = a.start + end / 10 - duration;
  if (duration < 0.1 || cue <= position + 4 || cue + duration > a.end) return null;
  // B's fade is independent of A's: finish before its first vocal, with a short edge ramp
  // for songs that start immediately with a voice. Do not suppress a whole opening phrase.
  let voice = first;
  while (voice < b.vocal_ratio.length && b.vocal_ratio[voice] < SILENT_VOICE) voice++;
  const fadeIn = Math.min(duration, 0.5, Math.max(0.02, b.start + voice / 10 - entry));
  return {
    a_start: cue,
    b_entry: entry,
    duration,
    handover: duration / 2,
    announce: duration / 2,
    clock_a: [
      [0, cue],
      [duration, cue + duration],
    ],
    clock_b: [
      [0, entry],
      [duration, entry + duration],
    ],
    incoming_gain: 1,
    grid_error_ms: 0,
    lead_beat: false,
    lead_body: false,
    band_knots: [
      [0, 1, 1, 1, 0, 0, 0],
      ...(fadeIn < duration
        ? [
            [
              fadeIn,
              1 - fadeIn / duration,
              1 - fadeIn / duration,
              1 - fadeIn / duration,
              1,
              1,
              1,
            ] as [number, number, number, number, number, number, number],
          ]
        : []),
      [duration, 0, 0, 0, 1, 1, 1],
    ],
    filter_knots: [],
  };
}
/** Prefer beat exchange to sweeping within the requested vocal limits. */
function transition(
  a: TrackAnalysis,
  b: TrackAnalysis,
  position: number,
  mode: AutoMixMode,
): MixPlan | null {
  const { tempoGap, tempoMultiples } = POLICIES[mode];
  // A fitted grid can settle on half or double the beat, so check both kinds against the beats.
  const matched = exchange(a, b, position, mode);
  if (matched && tempoFits(a, b, matched, tempoGap, tempoMultiples)) return matched;
  const filtered = sweep(a, b, position, mode);
  return filtered &&
    tempoFits(a, b, filtered, tempoGap, tempoMultiples) &&
    (!POLICIES[mode].steadySweep || steadySweep(a, b, filtered)) &&
    allows(a, b, filtered, mode)
    ? filtered
    : null;
}
export function planMix(
  a: TrackAnalysis,
  b: TrackAnalysis,
  position: number,
  mode: AutoMixMode = 'standard',
): MixPlan | null {
  if (mode === 'aggressive') {
    // Relax rejection limits only after trying the standard musical transition. Keep vocal
    // cues for landing, entry shaping and phrase timing in both passes.
    return (
      transition(a, b, position, 'standard') ??
      transition(a, b, position, mode) ??
      blend(a, b, position)
    );
  }
  return transition(a, b, position, mode) ?? quietBlend(a, b, position);
}
