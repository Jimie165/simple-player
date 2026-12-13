import { useEffect } from 'react';
import { listen } from '@tauri-apps/api/event';
import { audioService } from '@/services/audioService';
import { useLibraryStore } from '@/store/useLibraryStore';
import { usePlayerStore } from '@/store/usePlayerStore';
import type { AudioAdvancedEvent } from '@/types';
import { MixCoordinator } from '@/features/player/automix/coordinator';
import { isAutoMixPlatformSupported } from '@/features/player/automix/platform';

export interface AutoMixRuntimeOptions {
    listenAdvance?: (handler: (payload: AudioAdvancedEvent) => void) => Promise<() => void>;
}

export function startAutoMixRuntime(options?: AutoMixRuntimeOptions): () => void {
    if (!isAutoMixPlatformSupported()) {
        void audioService.setAutoMixEnabled(false).catch(() => {});
        return () => {};
    }
    const coordinator = new MixCoordinator();
    let disposed = false;
    let advancing = false;
    let revision = 0;
    let queuedSession = 0;
    let queuedToken = '';
    let queuedPath = '';
    let tokenCounter = 1;
    let lastSessionKey = '';
    let lastPairKey = '';
    let seekCancelledMix = false;

    const syncSettings = () => {
        const { autoMixEnabled, autoMixMode } = usePlayerStore.getState();
        coordinator.setEnabled(autoMixEnabled);
        coordinator.setMode(autoMixMode);
        void audioService.setAutoMixEnabled(autoMixEnabled).catch(console.error);
    };
    syncSettings();

    const cancelQueued = () => {
        const session = usePlayerStore.getState().playbackSessionId;
        if (queuedPath) {
            queuedSession = 0;
            queuedToken = '';
            queuedPath = '';
            void audioService.queueNext(session, '', null).catch(() => {});
        }
    };

    const syncQueuePair = async () => {
        const player = usePlayerStore.getState();
        const library = useLibraryStore.getState();

        if (
            disposed ||
            !player.autoMixEnabled ||
            player.mediaKind !== 'audio' ||
            !player.isAudioLoaded ||
            player.playbackSessionId <= 0 ||
            !player.playbackPath ||
            !player.metadata?.path
        ) {
            ++revision;
            lastSessionKey = '';
            lastPairKey = '';
            coordinator.setCurrent(0, null);
            cancelQueued();
            return;
        }

        const duration = player.metadata.duration ?? 0;
        const sessionKey = `${player.playbackSessionId}:${player.playbackPath}`;
        if (sessionKey !== lastSessionKey) {
            lastSessionKey = sessionKey;
            lastPairKey = '';
            coordinator.setCurrent(
                player.playbackSessionId,
                {
                    identity: player.playbackPath,
                    path: player.playbackPath,
                    duration,
                },
                player.currentTime,
            );
        }

        const nextIndex = library.getNextIndex(player.repeatMode);
        const nextSong = nextIndex >= 0 ? library.playlist[nextIndex] : undefined;
        if (!nextSong?.path || (nextIndex === library.currentSongIndex && player.repeatMode === 'one')) {
            if (queuedPath || lastPairKey) {
                ++revision;
                lastPairKey = '';
                coordinator.setNext('', null);
                cancelQueued();
            }
            return;
        }

        const pairKey = `${player.playbackSessionId}:${nextIndex}:${nextSong.path}`;
        if (pairKey === lastPairKey && queuedSession === player.playbackSessionId && queuedPath === nextSong.path) {
            return;
        }
        const currentRevision = ++revision;
        lastPairKey = pairKey;

        const token = `mix-${player.playbackSessionId}-${tokenCounter++}`;
        queuedSession = player.playbackSessionId;
        queuedToken = token;
        queuedPath = nextSong.path;

        const accepted = await audioService
            .queueNext(player.playbackSessionId, token, nextSong.path, nextSong)
            .catch(() => false);
        if (disposed || currentRevision !== revision) return;
        if (!accepted) {
            lastPairKey = '';
            if (queuedToken === token) {
                queuedSession = 0;
                queuedToken = '';
                queuedPath = '';
            }
            coordinator.setNext('', null);
            return;
        }

        coordinator.setNext(token, {
            identity: nextSong.path,
            path: nextSong.path,
            duration: nextSong.duration ?? 0,
        });
    };

    void syncQueuePair();

    const handleAdvance = (payload: AudioAdvancedEvent) => {
        if (disposed) return;
        const player = usePlayerStore.getState();
        if (player.mediaKind === 'video' || player.audioLoadingCount > 0) return;
        if (payload.session_id < player.playbackSessionId) return;

        const library = useLibraryStore.getState();
        const currentIndex = library.currentSongIndex;
        const expectedNextIndex = library.getNextIndex(player.repeatMode);
        let nextIndex = expectedNextIndex;
        if (
            nextIndex < 0 ||
            library.playlist[nextIndex]?.path !== payload.path
        ) {
            nextIndex = library.playlist.findIndex((item) => item.path === payload.path);
        }

        const nextSong =
            (nextIndex >= 0 ? library.playlist[nextIndex] : undefined) ??
            payload.metadata ??
            undefined;
        if (!nextSong?.path) return;

        advancing = true;
        try {
            ++revision;
            queuedSession = 0;
            queuedToken = '';
            queuedPath = '';
            lastPairKey = '';
            lastSessionKey = `${payload.session_id}:${nextSong.path}`;

            coordinator.advance(payload.session_id, payload.token, payload.position, {
                identity: nextSong.path,
                path: nextSong.path,
                duration: nextSong.duration ?? 0,
            });

            if (nextIndex >= 0 && nextIndex !== currentIndex) {
                library.setCurrentSongIndex(nextIndex);
            }

            player.setPlaybackSnapshot(
                {
                    session_id: payload.session_id,
                    status: payload.status,
                    path: payload.path,
                    position: payload.position,
                    duration: payload.duration,
                    volume: payload.volume,
                    playback_rate: payload.playback_rate,
                    mixing: payload.mixing,
                },
                nextSong,
                { autoMixAdvance: true },
            );
            void player.requestLyricsForPath(nextSong.path).catch(console.error);

            if (payload.token) {
                void audioService.confirmAdvance(payload.session_id, payload.token).catch(() => {});
            }
        } finally {
            advancing = false;
        }
        void syncQueuePair();
    };

    const unlistenAdvancePromise = options?.listenAdvance
        ? options.listenAdvance(handleAdvance)
        : listen<AudioAdvancedEvent>('audio:advanced', ({ payload }) => handleAdvance(payload));

    const unsubscribePlayer = usePlayerStore.subscribe((state, previous) => {
        if (advancing) return;

        if (
            state.autoMixEnabled !== previous.autoMixEnabled ||
            state.autoMixMode !== previous.autoMixMode
        ) {
            if (state.autoMixMode !== previous.autoMixMode && state.autoMixEnabled && !state.mixing) {
                // Requeue with a fresh token so even a rejected plan retires the old mode.
                coordinator.setNext('', null);
                lastPairKey = '';
            }
            syncSettings();
            if (state.autoMixEnabled && !previous.autoMixEnabled) {
                coordinator.invalidate();
                lastSessionKey = '';
                lastPairKey = '';
            }
            void syncQueuePair();
            return;
        }

        if (state.audioSeekInFlight && !previous.audioSeekInFlight) {
            seekCancelledMix = previous.mixing || state.mixing;
        }

        if (previous.audioSeekInFlight && !state.audioSeekInFlight) {
            coordinator.refresh(state.currentTime);
            const needsRequeue =
                seekCancelledMix ||
                !queuedPath ||
                queuedSession !== state.playbackSessionId;
            seekCancelledMix = false;
            if (needsRequeue) {
                lastPairKey = '';
                void syncQueuePair();
            }
            return;
        }

        if (
            state.playbackSessionId !== previous.playbackSessionId ||
            state.playbackPath !== previous.playbackPath ||
            state.isAudioLoaded !== previous.isAudioLoaded ||
            state.mediaKind !== previous.mediaKind ||
            state.repeatMode !== previous.repeatMode ||
            state.isShuffling !== previous.isShuffling ||
            (previous.mixing && !state.mixing)
        ) {
            void syncQueuePair();
        }
    });

    const unsubscribeLibrary = useLibraryStore.subscribe((state, previous) => {
        if (advancing) return;
        if (
            state.playlist !== previous.playlist ||
            state.currentSongIndex !== previous.currentSongIndex
        ) {
            void syncQueuePair();
        }
    });

    return () => {
        disposed = true;
        unsubscribePlayer();
        unsubscribeLibrary();
        void unlistenAdvancePromise.then((fn) => fn()).catch(() => {});
        cancelQueued();
        void coordinator.close();
    };
}

export function useAutoMixRuntime() {
    useEffect(() => startAutoMixRuntime(), []);
}
