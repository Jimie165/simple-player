import { audioService } from '@/services/audioService';
import type { PlaybackSnapshot } from '@/types';
import { planMix } from '@/features/player/automix/planner';
import type { AutoMixMode, TrackAnalysis } from '@/features/player/automix/types';

export interface MixSource {
    identity: string;
    duration: number;
    path: string;
}

/** Inference starts this far into a track, so tracks skipped early cost none. */
const SETTLE_MS = 10_000;
/** It starts no later than this before the end: both windows, plus a download, before the mix. */
const LEAD_SECONDS = 90;

let nextAnalysisRequestId = 1;

function sleepWithAbort(ms: number, signal: AbortSignal): Promise<void> {
    if (ms <= 0) return Promise.resolve();
    if (signal.aborted) return Promise.resolve();
    return new Promise((resolve) => {
        const timer = window.setTimeout(() => {
            signal.removeEventListener('abort', onAbort);
            resolve();
        }, ms);
        const onAbort = () => {
            window.clearTimeout(timer);
            resolve();
        };
        signal.addEventListener('abort', onAbort, { once: true });
    });
}

async function analyzeWithCancel(
    path: string,
    duration: number,
    role: 'head' | 'tail',
    signal: AbortSignal,
    ready: Promise<void>,
): Promise<TrackAnalysis> {
    if (signal.aborted) throw signal.reason ?? new DOMException('Aborted', 'AbortError');
    const cacheRequestId = nextAnalysisRequestId++;
    const cached = await audioService.analyzeAutoMixTrack(path, duration, role, cacheRequestId, true);
    if (signal.aborted) throw signal.reason ?? new DOMException('Aborted', 'AbortError');
    if (cached) return cached;

    await ready;
    if (signal.aborted) throw signal.reason ?? new DOMException('Aborted', 'AbortError');

    const requestId = nextAnalysisRequestId++;
    const onAbort = () => {
        void audioService.cancelAutoMixAnalysis(requestId).catch(() => {});
    };
    signal.addEventListener('abort', onAbort, { once: true });
    try {
        const result = await audioService.analyzeAutoMixTrack(path, duration, role, requestId, false);
        if (signal.aborted) throw signal.reason ?? new DOMException('Aborted', 'AbortError');
        if (!result) throw new Error('音频分析返回空结果');
        return result;
    } finally {
        signal.removeEventListener('abort', onAbort);
    }
}

/**
 * Owns one queue pair. Analysis lives as long as the pair; seeks only re-plan against it.
 * Late replies can never install a plan into a newer session/token.
 */
export class MixCoordinator {
    private enabled = false;
    private mode: AutoMixMode = 'standard';
    private current: { session: number; source: MixSource; since: number } | null = null;
    private next: { token: string; source: MixSource } | null = null;
    private analysis: {
        key: string;
        controller: AbortController;
        result: Promise<[TrackAnalysis, TrackAnalysis]>;
        wake: () => void;
    } | null = null;
    private task = new AbortController();
    private pending: Promise<void> = Promise.resolve();

    setMode(mode: AutoMixMode): void {
        if (this.mode === mode) return;
        this.mode = mode;
        this.schedule();
    }

    setEnabled(enabled: boolean): void {
        if (this.enabled === enabled) return;
        this.enabled = enabled;
        this.schedule();
    }

    setCurrent(session: number, source: MixSource | null, position = 0): void {
        this.current = source
            ? { session, source, since: performance.now() - position * 1000 }
            : null;
        this.next = null;
        this.schedule();
    }

    setNext(token: string, source: MixSource | null): void {
        if (source && this.next?.token === token && this.next.source.identity === source.identity) {
            return;
        }
        this.next = source ? { token, source } : null;
        this.schedule();
    }

    advance(session: number, token: string, position: number, fallback?: MixSource): void {
        const source = this.next?.token === token ? this.next.source : (fallback ?? null);
        this.current = source
            ? { session, source, since: performance.now() - position * 1000 }
            : null;
        this.next = null;
        this.schedule();
    }

    invalidate(): void {
        this.task.abort();
        this.analysis?.controller.abort();
        this.analysis = null;
    }

    /** Re-plans after a seek; the pair's analysis keeps running, or starts now. */
    refresh(position?: number): void {
        if (position !== undefined && Number.isFinite(position) && this.current) {
            this.current.since = performance.now() - position * 1000;
        }
        this.analysis?.wake();
        this.schedule();
    }

    async close(): Promise<void> {
        this.invalidate();
        await this.pending;
    }

    private analyze(
        current: { source: MixSource; since: number },
        next: { source: MixSource },
    ): Promise<[TrackAnalysis, TrackAnalysis]> {
        const key = JSON.stringify([current.source.identity, next.source.identity]);
        if (this.analysis?.key === key) return this.analysis.result;
        this.analysis?.controller.abort();
        const controller = new AbortController();
        const { signal } = controller;
        const settle = new AbortController();
        const elapsed = performance.now() - current.since;
        const wait = Math.min(
            SETTLE_MS - elapsed,
            (current.source.duration - LEAD_SECONDS) * 1000 - elapsed,
        );
        const ready =
            wait > 0
                ? sleepWithAbort(wait, AbortSignal.any([signal, settle.signal]))
                : Promise.resolve();
        const result = (async (): Promise<[TrackAnalysis, TrackAnalysis]> => {
            const a = await analyzeWithCancel(
                current.source.path,
                current.source.duration,
                'tail',
                signal,
                ready,
            );
            if (signal.aborted) throw signal.reason ?? new DOMException('Aborted', 'AbortError');
            const b = await analyzeWithCancel(
                next.source.path,
                next.source.duration,
                'head',
                signal,
                ready,
            );
            return [a, b];
        })();
        result.catch(() => {
            if (this.analysis?.result === result) this.analysis = null;
        });
        this.analysis = { key, controller, result, wake: () => settle.abort() };
        return result;
    }

    private schedule(): void {
        this.task.abort();
        this.task = new AbortController();
        const { signal } = this.task;
        const current = this.current;
        const next = this.next;
        const mode = this.mode;
        if (!this.enabled || !current || !next) {
            this.analysis?.controller.abort();
            this.analysis = null;
            return;
        }
        const analysis = this.analyze(current, next);
        const analysisSignal = this.analysis!.controller.signal;
        this.pending = (async () => {
            const [a, b] = await analysis;
            if (signal.aborted) return;
            const snapshot: PlaybackSnapshot = await audioService.getPlaybackSnapshot();
            if (signal.aborted) return;
            if (snapshot.session_id !== current.session || snapshot.path !== current.source.identity) {
                return;
            }
            const plan = planMix(a, b, snapshot.position, mode);
            if (!plan) {
                console.info('[automix] No covered, confident transition; playing in sequence');
                return;
            }
            if (signal.aborted) return;
            const accepted = await audioService.setAutoMixPlan(current.session, next.token, plan);
            if (accepted) {
                console.info('[automix] Plan scheduled', {
                    aStart: plan.a_start,
                    bEntry: plan.b_entry,
                    duration: plan.duration,
                });
            } else {
                console.info('[automix] Plan arrived after its preparation deadline; playing in sequence');
            }
        })().catch((error: unknown) => {
            if (!signal.aborted && !analysisSignal.aborted) {
                console.warn('[automix] Analysis unavailable; playing in sequence', error);
            }
        });
    }
}
