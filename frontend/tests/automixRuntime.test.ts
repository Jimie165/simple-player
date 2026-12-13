import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest';
import { MixCoordinator } from '@/features/player/automix/coordinator';
import { startAutoMixRuntime } from '@/features/player/runtime/useAutoMixRuntime';
import type { TrackAnalysis } from '@/features/player/automix/types';
import { useLibraryStore } from '@/store/useLibraryStore';
import { usePlayerStore } from '@/store/usePlayerStore';
import type { AudioAdvancedEvent, PlaybackSnapshot, SongMetadata } from '@/types';

const { mockAudioService } = vi.hoisted(() => ({
    mockAudioService: {
        setAutoMixEnabled: vi.fn<() => Promise<void>>(),
        queueNext: vi.fn<
            (
                sessionId: number,
                token: string,
                path: string | null,
                metadata?: SongMetadata | null,
            ) => Promise<boolean>
        >(),
        analyzeAutoMixTrack: vi.fn<
            (
                file: string,
                duration: number,
                role: 'head' | 'tail',
                requestId: number,
                cacheOnly?: boolean,
            ) => Promise<TrackAnalysis | null>
        >(),
        cancelAutoMixAnalysis: vi.fn<() => Promise<void>>(),
        getPlaybackSnapshot: vi.fn<() => Promise<PlaybackSnapshot>>(),
        setAutoMixPlan: vi.fn<() => Promise<boolean>>(),
        confirmAdvance: vi.fn<() => Promise<boolean>>(),
        getLyrics: vi.fn<() => Promise<null>>(),
    },
}));

vi.mock('@/features/player/automix/platform', () => ({
    isAutoMixPlatformSupported: () => true,
}));

vi.mock('@/services/audioService', () => ({
    audioService: mockAudioService,
}));

function makeSong(name: string, duration = 60): SongMetadata & { path: string; duration: number } {
    return {
        id: name.charCodeAt(0),
        path: `C:/music/${name}.flac`,
        title: name,
        artist: 'Artist',
        album: 'Album',
        duration,
    };
}

function makeAnalysis(period = 0.5): TrackAnalysis {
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

const flushMicrotasks = async () => {
    for (let i = 0; i < 10; i++) {
        await Promise.resolve();
    }
};

describe('AutoMix runtime & MixCoordinator', () => {
    let cleanupRuntime: (() => void) | null = null;

    beforeEach(() => {
        vi.clearAllMocks();
        mockAudioService.setAutoMixEnabled.mockResolvedValue();
        mockAudioService.queueNext.mockResolvedValue(true);
        mockAudioService.analyzeAutoMixTrack.mockResolvedValue(makeAnalysis());
        mockAudioService.cancelAutoMixAnalysis.mockResolvedValue();
        mockAudioService.setAutoMixPlan.mockResolvedValue(true);
        mockAudioService.confirmAdvance.mockResolvedValue(true);
        mockAudioService.getLyrics.mockResolvedValue(null);
    });

    afterEach(() => {
        cleanupRuntime?.();
        cleanupRuntime = null;
        usePlayerStore.setState({
            autoMixEnabled: false,
            autoMixMode: 'standard',
            isPlaying: false,
            isAudioLoaded: false,
            mediaKind: null,
            playbackSessionId: 0,
            playbackPath: null,
            metadata: null,
            currentTime: 0,
            playbackRate: 1,
            mixing: false,
            autoMixTransitionSessionId: null,
            audioSeekInFlight: false,
            audioLoadingCount: 0,
            repeatMode: 'off',
            isShuffling: false,
        });
        useLibraryStore.setState({
            playlist: [],
            currentSongIndex: -1,
        });
    });

    test('recovers coordinator current source on advance even when token mismatches', async () => {
        const songA = makeSong('A');
        const songB = makeSong('B');
        mockAudioService.getPlaybackSnapshot.mockResolvedValue({
            session_id: 2,
            status: 'playing',
            path: songB.path,
            position: 1.2,
            duration: 60,
            volume: 0.7,
            playback_rate: 1.0,
            mixing: false,
        });

        const coordinator = new MixCoordinator();
        coordinator.setEnabled(true);
        coordinator.setCurrent(1, { identity: songA.path, path: songA.path, duration: 60 }, 0);
        coordinator.setNext('tok-1', { identity: songB.path, path: songB.path, duration: 60 });

        // Mismatched token falls back to provided MixSource instead of nulling current.
        coordinator.advance(2, 'stale-token', 1.2, {
            identity: songB.path,
            path: songB.path,
            duration: 60,
        });
        const songC = makeSong('C');
        coordinator.setNext('tok-2', { identity: songC.path, path: songC.path, duration: 60 });
        await flushMicrotasks();

        expect(mockAudioService.setAutoMixPlan).toHaveBeenCalledWith(
            2,
            'tok-2',
            expect.objectContaining({ a_start: expect.any(Number) as number }),
        );
        await coordinator.close();
    });

    test('continuous A -> B -> C handover updates store atomically and queues C after mixing ends', async () => {
        const songA = makeSong('A');
        const songB = makeSong('B');
        const songC = makeSong('C');
        useLibraryStore.setState({
            playlist: [songA, songB, songC],
            currentSongIndex: 0,
        });
        usePlayerStore.setState({
            autoMixEnabled: true,
            autoMixMode: 'standard',
            isPlaying: true,
            isAudioLoaded: true,
            mediaKind: 'audio',
            playbackSessionId: 1,
            playbackPath: songA.path,
            metadata: songA,
            currentTime: 20,
            mixing: false,
        });

        let snapshotSession = 1;
        let snapshotPath = songA.path;
        mockAudioService.getPlaybackSnapshot.mockImplementation(() =>
            Promise.resolve({
                session_id: snapshotSession,
                status: 'playing',
                path: snapshotPath,
                position: 20,
                duration: 60,
                volume: 0.7,
                playback_rate: 1,
                mixing: false,
            }),
        );

        let emitAdvance: ((payload: AudioAdvancedEvent) => void) | null = null;
        cleanupRuntime = startAutoMixRuntime({
            listenAdvance: (handler) => {
                emitAdvance = handler;
                return Promise.resolve(() => {
                    emitAdvance = null;
                });
            },
        });
        await flushMicrotasks();

        expect(mockAudioService.queueNext).toHaveBeenCalledWith(
            1,
            expect.stringMatching(/^mix-1-/),
            songB.path,
            songB,
        );
        expect(mockAudioService.setAutoMixPlan).toHaveBeenCalledTimes(1);

        const firstToken = mockAudioService.queueNext.mock.calls[0][1];

        // Trigger A -> B handover while mixing is still true (track A fading out).
        // Simulate backend rejecting queueNext while mixing == true.
        mockAudioService.queueNext.mockResolvedValueOnce(false);
        snapshotSession = 2;
        snapshotPath = songB.path;
        emitAdvance!({
            session_id: 2,
            previous_session: 1,
            token: firstToken,
            status: 'playing',
            path: songB.path,
            position: 1.5,
            duration: 60,
            volume: 0.7,
            playback_rate: 1.04,
            mixing: true,
            metadata: songB,
        });
        await flushMicrotasks();

        const midState = usePlayerStore.getState();
        expect(midState.playbackSessionId).toBe(2);
        expect(midState.metadata?.path).toBe(songB.path);
        expect(midState.playbackRate).toBe(1.04);
        expect(midState.mixing).toBe(true);
        expect(midState.autoMixTransitionSessionId).toBe(2);
        expect(useLibraryStore.getState().currentSongIndex).toBe(1);

        // Once mixing flips true -> false, runtime retries queueNext for C and schedules B -> C.
        mockAudioService.queueNext.mockResolvedValueOnce(true);
        usePlayerStore.getState().setPlaybackSnapshot({
            session_id: 2,
            status: 'playing',
            path: songB.path,
            position: 4.0,
            duration: 60,
            volume: 0.7,
            playback_rate: 1.0,
            mixing: false,
        });
        await flushMicrotasks();

        const cCall = [...mockAudioService.queueNext.mock.calls]
            .reverse()
            .find((call) => call[0] === 2 && call[2] === songC.path);
        expect(cCall).toBeDefined();
        expect(mockAudioService.setAutoMixPlan).toHaveBeenCalledTimes(2);
        expect(mockAudioService.setAutoMixPlan).toHaveBeenLastCalledWith(
            2,
            cCall![1],
            expect.objectContaining({ a_start: expect.any(Number) as number }),
        );
    });

    test('changing mode replaces a pending plan token but preserves an active blend', async () => {
        const a = makeSong('A');
        const b = makeSong('B');
        useLibraryStore.setState({ playlist: [a, b], currentSongIndex: 0 });
        usePlayerStore.setState({
            autoMixEnabled: true, autoMixMode: 'standard', isAudioLoaded: true,
            mediaKind: 'audio', playbackSessionId: 1, playbackPath: a.path, metadata: a,
            mixing: false,
        });
        cleanupRuntime = startAutoMixRuntime({ listenAdvance: () => Promise.resolve(() => {}) });
        await flushMicrotasks();
        usePlayerStore.getState().setAutoMixMode('conservative');
        await flushMicrotasks();
        const calls = mockAudioService.queueNext.mock.calls;
        expect(calls).toHaveLength(2);
        expect(calls[1][1]).not.toBe(calls[0][1]);
        expect(calls[1][2]).toBe(b.path);
        usePlayerStore.setState({ mixing: true });
        usePlayerStore.getState().setAutoMixMode('standard');
        expect(calls).toHaveLength(2);
    });

    test('duplicate syncQueuePair for unchanged pair does not invalidate in-flight queueNext', async () => {
        const songA = makeSong('A');
        const songB = makeSong('B');
        useLibraryStore.setState({
            playlist: [songA, songB],
            currentSongIndex: 0,
        });
        usePlayerStore.setState({
            autoMixEnabled: true,
            autoMixMode: 'standard',
            isPlaying: true,
            isAudioLoaded: true,
            mediaKind: 'audio',
            playbackSessionId: 1,
            playbackPath: songA.path,
            metadata: songA,
            currentTime: 5,
        });
        mockAudioService.getPlaybackSnapshot.mockResolvedValue({
            session_id: 1,
            status: 'playing',
            path: songA.path,
            position: 5,
            duration: 60,
            volume: 0.7,
            playback_rate: 1,
            mixing: false,
        });

        let resolveQueue!: (accepted: boolean) => void;
        mockAudioService.queueNext.mockImplementationOnce(
            () =>
                new Promise<boolean>((resolve) => {
                    resolveQueue = resolve;
                }),
        );

        cleanupRuntime = startAutoMixRuntime({
            listenAdvance: () => Promise.resolve(() => {}),
        });

        // Trigger a store subscription event while queueNext is still pending for the same pair.
        useLibraryStore.setState({ playlist: [songA, songB], currentSongIndex: 0 });
        expect(mockAudioService.queueNext).toHaveBeenCalledTimes(1);

        resolveQueue(true);
        await flushMicrotasks();

        expect(mockAudioService.setAutoMixPlan).toHaveBeenCalledTimes(1);
    });
});
