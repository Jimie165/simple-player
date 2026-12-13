import { useCallback, useEffect, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';

import { usePlayerStore } from '@/store/usePlayerStore';
import { useLibraryStore } from '@/store/useLibraryStore';
import { useNavigationStore } from '@/store/useNavigationStore';
import { useTheme } from '@/hooks/useTheme';
import { usePlaybackActions } from '@/hooks/playback/usePlaybackActions';

import { PlayerBackground } from '@/features/player/now-playing/background/PlayerBackground';
import NowPlayingTopBar from '@/features/player/now-playing/toolbar/NowPlayingTopBar';
import NowPlayingLyricsToggle from '@/features/player/now-playing/toolbar/NowPlayingLyricsToggle';
import NowPlayingQueueToggle from '@/features/player/now-playing/toolbar/NowPlayingQueueToggle';
import { sidePanelToolbarHeight } from '@/features/player/now-playing/shared/panelMask';
import {
    NowPlayingNarrowPanelLayout,
    NowPlayingStandardLayout,
} from '@/features/player/now-playing/layouts/NowPlayingLayouts';
import { useNowPlayingPanels } from '@/features/player/now-playing/hooks/useNowPlayingPanels';
import { useCoverBackground } from '@/features/player/now-playing/hooks/useCoverBackground';
import { usePlayerFullscreen } from '@/features/player/hooks/usePlayerFullscreen';
import { useImmersivePlaybackControls } from '@/features/player/now-playing/hooks/useImmersivePlaybackControls';
import { useNarrowPanelControls } from '@/features/player/now-playing/hooks/useNarrowPanelControls';
import { useLowFrequencyLevel } from '@/features/player/now-playing/hooks/useLowFrequencyLevel';

export default function NowPlayingView({
    onClose,
    onOpened,
    onClosed,
    isOpen,
    mainContentWidth,
}: {
    onClose: () => void;
    onOpened: () => void;
    onClosed?: () => void;
    isOpen: boolean;
    mainContentWidth: number;
}) {
    const metadata = usePlayerStore(state => state.metadata);
    const isPlaying = usePlayerStore(state => state.isPlaying);
    const isShuffling = usePlayerStore(state => state.isShuffling);
    const repeatMode = usePlayerStore(state => state.repeatMode);
    const toggleRepeat = usePlayerStore(state => state.toggleRepeat);
    const volume = usePlayerStore(state => state.volume);
    const isQueueOpen = usePlayerStore(state => state.isQueueOpen);
    const isLyricsOpen = usePlayerStore(state => state.isLyricsOpen);
    const lyricsDocument = usePlayerStore(state => state.lyricsDocument);
    const lyricsStatus = usePlayerStore(state => state.lyricsStatus);
    const lyricsPath = usePlayerStore(state => state.lyricsPath);
    const setPlaybackTime = usePlayerStore(state => state.setPlaybackTime);
    const requestLyricsForPath = usePlayerStore(state => state.requestLyricsForPath);

    const toggleFavorite = useLibraryStore(state => state.toggleFavorite);
    const push = useNavigationStore(state => state.push);
    const { playNext, playPrev, seek, setVolume, togglePlayback, toggleShuffle } = usePlaybackActions();
    const { playerEffectMode, reactiveBackgroundEnabled } = useTheme();
    const lowFrequencyRef = useLowFrequencyLevel(
        isOpen && isPlaying && playerEffectMode === 'animation' && reactiveBackgroundEnabled,
    );

    const [marqueeResetToken, setMarqueeResetToken] = useState(0);
    const isNarrowPanelLayout = mainContentWidth < 560 && (isQueueOpen || isLyricsOpen);
    const coverScale = isPlaying ? 1 : 0.85;
    // Load on first open, then reuse the paused renderer instead of recreating WebGL on every open.
    const [resourcesMounted, setResourcesMounted] = useState(false);
    if (isOpen && !resourcesMounted) setResourcesMounted(true);
    const visibleMetadata = resourcesMounted ? metadata : null;
    const bgArtwork = useCoverBackground(visibleMetadata);
    const coverShellRef = useRef<HTMLDivElement>(null);
    const controlsRef = useRef<HTMLDivElement>(null);
    const standardGroupRef = useRef<HTMLDivElement>(null);

    const {
        narrowControlsVisible,
        narrowControlsRef,
        revealNarrowControls,
        handleNarrowPanelScroll,
        handleNarrowActivity,
        handleNarrowPointerMove,
        handleNarrowControlsPointerEnter,
        handleNarrowControlsPointerMove,
        handleNarrowControlsPointerLeave,
    } = useNarrowPanelControls({
        isOpen,
        isNarrowPanelLayout,
        isQueueOpen,
        isLyricsOpen,
    });
    const panelTogglesVisible = !isNarrowPanelLayout || narrowControlsVisible;
    const handleBeforeNarrowClose = useCallback(() => {
        revealNarrowControls(false);
    }, [revealNarrowControls]);

    const {
        queueMounted,
        queueScrollToTopSignal,
        lyricsMounted,
        panelFlipTarget,
        isPanelFlipping,
        closingPanel,
        handleToggleQueue,
        handleToggleLyrics,
    } = useNowPlayingPanels({
        isOpen,
        isQueueOpen,
        isLyricsOpen,
        lyricsStatus,
        mainContentWidth,
        isNarrowPanelLayout,
        onBeforeNarrowClose: handleBeforeNarrowClose,
    });

    const {
        displayVolume,
        handleSeekChange,
        handleSeekStart,
        handleSeekEnd,
        handleVolumeChange,
        handleVolumeSeekStart,
        handleVolumeSeekEnd,
    } = useImmersivePlaybackControls({
        volume,
        setVolume,
        setPlaybackTime,
        seek,
        onNarrowActivity: handleNarrowActivity,
    });

    const { isFullscreen, toggleFullscreen } = usePlayerFullscreen(isOpen);
    const handlePlayPrev = useCallback(() => {
        void playPrev(usePlayerStore.getState().currentTime);
    }, [playPrev]);

    useEffect(() => {
        if (!isOpen) return;
        const frame = requestAnimationFrame(() => setMarqueeResetToken((v) => v + 1));
        return () => cancelAnimationFrame(frame);
    }, [isOpen]);

    useEffect(() => {
        if (metadata?.path && metadata.path !== lyricsPath) {
            void (requestLyricsForPath(metadata.path)).catch(console.error);
        }
        if (!metadata?.path && lyricsPath !== null) {
            void (requestLyricsForPath(undefined)).catch(console.error);
        }
    }, [metadata?.path, lyricsPath, requestLyricsForPath]);

    useEffect(() => {
        if (!isOpen || isNarrowPanelLayout) return;

        let cleanup: (() => void) | undefined;
        const timer = setTimeout(() => {
            const cover = coverShellRef.current;
            const controls = controlsRef.current;
            const group = standardGroupRef.current;
            const viewport = group?.closest('[data-now-playing-root]');
            if (!cover || !controls || !group || !viewport) return;

            let frame = 0;
            const updateLayout = () => {
                const coverRect = cover.getBoundingClientRect();
                controls.style.width = `${coverRect.width}px`;
                const viewportRect = viewport.getBoundingClientRect();
                const controlsBottom = controls.getBoundingClientRect().bottom;
                const currentOffset = parseFloat(group.style.top) || 0;
                const offset = currentOffset + (viewportRect.top + viewportRect.bottom - coverRect.top - controlsBottom) / 2;
                group.style.top = `${offset}px`;
            };
            const observer = new ResizeObserver(() => {
                cancelAnimationFrame(frame);
                frame = requestAnimationFrame(updateLayout);
            });
            updateLayout();
            observer.observe(cover);
            observer.observe(controls);
            observer.observe(viewport);
            cleanup = () => {
                cancelAnimationFrame(frame);
                observer.disconnect();
                group.style.removeProperty('top');
            };
        }, 0);

        return () => {
            clearTimeout(timer);
            cleanup?.();
        };
    }, [isOpen, isNarrowPanelLayout]);

    const layoutProps = {
        metadata: visibleMetadata,
        bgArtwork,
        coverScale,
        isPlaying,
        isShuffling,
        toggleShuffle,
        playPrev: handlePlayPrev,
        togglePlay: () => void togglePlayback(),
        playNext,
        toggleRepeat,
        repeatMode,
        handleSeekChange,
        handleSeekStart,
        handleSeekEnd,
        localVolume: displayVolume,
        handleVolumeChange,
        handleVolumeSeekStart,
        handleVolumeSeekEnd,
        marqueeResetToken,
        onClose,
        push,
        toggleFavorite,
        isQueueOpen,
        isLyricsOpen,
        queueMounted,
        lyricsMounted,
        panelFlipTarget,
        isPanelFlipping,
        queueScrollToTopSignal,
        lyricsDocument,
        lyricsPath,
        lyricsStatus,
        seek,
    };

    return (
        <motion.div
            initial={{ y: '100%' }}
            animate={{
                y: isOpen ? 0 : '100%',
                pointerEvents: isOpen ? 'auto' : 'none'
            }}
            transition={{ duration: 0.29, ease: [0.42, 0, 0.58, 1] }}
            onAnimationComplete={() => {
                if (isOpen) onOpened();
                else onClosed?.();
            }}
            style={{ willChange: isOpen ? 'transform' : 'auto', backfaceVisibility: 'hidden' }}
            className="absolute inset-0 z-200 flex flex-col overflow-hidden bg-neutral-900 [--np-icon-size:clamp(1.5rem,min(3.415vh,6vw),2.45rem)] [--np-action-icon-size:min(var(--np-icon-size),max(1.25rem,3.415vh))] [--np-panel-toggle-size:calc(var(--np-action-icon-size)*10/7)]"
            onPointerDown={handleNarrowPointerMove}
            data-now-playing-root
            onPointerMove={handleNarrowPointerMove}
            onPointerUp={handleNarrowPointerMove}
            onPointerCancel={handleNarrowPointerMove}
        >
            <PlayerBackground
                src={bgArtwork.src}
                active={isOpen}
                variant={playerEffectMode === 'animation' ? 'fluid' : 'isolation'}
                lowFrequencyRef={lowFrequencyRef}
            />

            <NowPlayingTopBar
                isFullscreen={isFullscreen}
                onClose={onClose}
                toggleFullscreen={() => { void toggleFullscreen().catch(console.error); }}
            />

            <div className="relative flex-1 min-h-0 w-full overflow-hidden">
                <AnimatePresence initial={false}>
                    {isNarrowPanelLayout ? (
                        <NowPlayingNarrowPanelLayout
                            {...layoutProps}
                            closingPanel={closingPanel}
                            narrowControlsVisible={narrowControlsVisible}
                            narrowControlsRef={narrowControlsRef}
                            handleNarrowPanelScroll={handleNarrowPanelScroll}
                            handleNarrowControlsPointerEnter={handleNarrowControlsPointerEnter}
                            handleNarrowControlsPointerMove={handleNarrowControlsPointerMove}
                            handleNarrowControlsPointerLeave={handleNarrowControlsPointerLeave}
                        />
                    ) : (
                        <NowPlayingStandardLayout
                            {...layoutProps}
                            mainContentWidth={mainContentWidth}
                            coverShellRef={coverShellRef}
                            controlsRef={controlsRef}
                            groupRef={standardGroupRef}
                        />
                    )}
                </AnimatePresence>

                <motion.div
                    className="absolute bottom-0 right-[clamp(1.5rem,4.4vw,4rem)] z-40 flex items-center mix-blend-plus-lighter pointer-events-none"
                    style={{ height: sidePanelToolbarHeight }}
                    initial={false}
                    animate={{ opacity: panelTogglesVisible ? 1 : 0 }}
                    transition={{ duration: 0.22, ease: 'easeOut' }}
                >
                    <div
                        className="flex items-center gap-[calc(var(--np-action-icon-size)*6/7)]"
                        inert={!isOpen || !panelTogglesVisible}
                        style={{ pointerEvents: isOpen && panelTogglesVisible ? 'auto' : 'none' }}
                        onPointerEnter={handleNarrowControlsPointerEnter}
                        onPointerMove={handleNarrowControlsPointerMove}
                        onPointerLeave={handleNarrowControlsPointerLeave}
                    >
                        <NowPlayingLyricsToggle
                            isLyricsOpen={isLyricsOpen}
                            hasLyrics={(lyricsStatus !== 'empty' && lyricsStatus !== 'error') || isLyricsOpen}
                            onToggle={handleToggleLyrics}
                        />
                        <NowPlayingQueueToggle isQueueOpen={isQueueOpen} onToggle={handleToggleQueue} />
                    </div>
                </motion.div>
            </div>
        </motion.div>
    );
}
