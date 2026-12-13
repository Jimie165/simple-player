import type { CSSProperties, RefObject } from 'react';
import clsx from 'clsx';
import { motion } from 'framer-motion';
import type { SongMetadata, LyricsDocument } from '@/types';
import type { CoverArtwork } from '@/features/player/now-playing/hooks/useCoverBackground';
import type { ViewState } from '@/store/useNavigationStore';
import NowPlayingControlsSection, {
    NowPlayingNarrowBottomControls,
    NowPlayingNarrowHeader,
} from '@/features/player/now-playing/controls/NowPlayingControlsSection';
import { NowPlayingCover } from '@/features/player/now-playing/layouts/NowPlayingCover';
import NowPlayingQueuePanel from '@/features/player/now-playing/panels/NowPlayingQueuePanel';
import NowPlayingLyricsPanel from '@/features/player/now-playing/panels/NowPlayingLyricsPanel';
import { sidePanelToolbarHeight } from '@/features/player/now-playing/shared/panelMask';
import type { SidePanel } from '@/features/player/now-playing/shared/types';

interface BaseLayoutProps {
    metadata: SongMetadata | null;
    bgArtwork: CoverArtwork;
    coverScale: number;
    isPlaying: boolean;
    isShuffling: boolean;
    toggleShuffle: () => void;
    playPrev: () => void;
    togglePlay: () => void;
    playNext: () => void;
    toggleRepeat: () => void;
    repeatMode: 'off' | 'all' | 'one';
    handleSeekChange: (value: number) => void;
    handleSeekStart: () => void;
    handleSeekEnd: () => void;
    localVolume: number;
    handleVolumeChange: (value: number) => void;
    handleVolumeSeekStart: () => void;
    handleVolumeSeekEnd: () => void;
    marqueeResetToken: number;
    onClose: () => void;
    push: (entry: ViewState) => void;
    toggleFavorite: (song: SongMetadata) => Promise<void>;
    isQueueOpen: boolean;
    isLyricsOpen: boolean;
    queueMounted: boolean;
    lyricsMounted: boolean;
    panelFlipTarget: SidePanel | null;
    isPanelFlipping: boolean;
    queueScrollToTopSignal: number;
    lyricsDocument: LyricsDocument | null;
    lyricsPath: string | null;
    lyricsStatus: 'idle' | 'loading' | 'ready' | 'empty' | 'error';
    seek: (time: number) => void;
}

export function NowPlayingNarrowPanelLayout({
    metadata,
    bgArtwork,
    coverScale,
    isPlaying,
    isShuffling,
    toggleShuffle,
    playPrev,
    togglePlay,
    playNext,
    toggleRepeat,
    repeatMode,
    handleSeekChange,
    handleSeekStart,
    handleSeekEnd,
    localVolume,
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
    closingPanel,
    narrowControlsVisible,
    narrowControlsRef,
    handleNarrowPanelScroll,
    handleNarrowControlsPointerEnter,
    handleNarrowControlsPointerMove,
    handleNarrowControlsPointerLeave,
}: BaseLayoutProps & {
    closingPanel: SidePanel | null;
    narrowControlsVisible: boolean;
    narrowControlsRef: RefObject<HTMLDivElement | null>;
    handleNarrowPanelScroll: (direction: 'up' | 'down', delta?: number) => void;
    handleNarrowControlsPointerEnter: () => void;
    handleNarrowControlsPointerMove: () => void;
    handleNarrowControlsPointerLeave: () => void;
}) {
    // 布局包装层不建立独立堆叠上下文，让控制区直接与播放器背景混合。
    return (
        <motion.div
            key="narrow-panel-layout"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{
                opacity: 0,
                transition: { duration: closingPanel ? 0.35 : 0.2, ease: 'easeOut' },
            }}
            transition={{ duration: 0.4, ease: [0.32, 0.72, 0, 1] }}
            className="absolute inset-0 flex flex-col px-5 pb-5"
        >
            <div className="flex items-center gap-3 shrink-0 pt-1 pb-2">
                <NowPlayingCover
                    metadata={metadata}
                    artwork={bgArtwork}
                    coverScale={coverScale}
                    isPlaying={isPlaying}
                    compact
                />
                <div className="min-w-0 flex-1">
                    <NowPlayingNarrowHeader
                        metadata={metadata}
                        marqueeResetToken={marqueeResetToken}
                        onClose={onClose}
                        push={push}
                        toggleFavorite={toggleFavorite}
                    />
                </div>
            </div>

            <div data-narrow-panel-viewport className="relative flex-1 min-h-0">
                {!closingPanel && (
                    <>
                        <NowPlayingQueuePanel
                            variant="narrow"
                            isQueueOpen={isQueueOpen}
                            queueMounted={queueMounted}
                            panelFlipTarget={panelFlipTarget}
                            isPanelFlipping={isPanelFlipping}
                            onClose={onClose}
                            queueScrollToTopSignal={queueScrollToTopSignal}
                            onUserScrollDirection={handleNarrowPanelScroll}
                            narrowControlsVisible={narrowControlsVisible}
                        />

                        <NowPlayingLyricsPanel
                            variant="narrow"
                            isLyricsOpen={isLyricsOpen}
                            lyricsMounted={lyricsMounted}
                            panelFlipTarget={panelFlipTarget}
                            isPanelFlipping={isPanelFlipping}
                            lyricsDocument={lyricsDocument}
                            lyricsPath={lyricsPath}
                            lyricsStatus={lyricsStatus}
                            onSeek={seek}
                            onUserScrollDirection={handleNarrowPanelScroll}
                            narrowControlsVisible={narrowControlsVisible}
                        />
                    </>
                )}
            </div>

            <motion.div
                ref={narrowControlsRef}
                className="absolute left-[clamp(1rem,5vw,2rem)] right-[clamp(1rem,5vw,2rem)] pb-[calc(var(--np-panel-toggle-size)+1.5rem)]"
                style={{ bottom: `calc((${sidePanelToolbarHeight} - var(--np-panel-toggle-size)) / 2)` }}
                onPointerEnter={handleNarrowControlsPointerEnter}
                onPointerMove={handleNarrowControlsPointerMove}
                onPointerLeave={handleNarrowControlsPointerLeave}
                initial={false}
                animate={{
                    opacity: narrowControlsVisible ? 1 : 0,
                    y: narrowControlsVisible ? 0 : 28,
                    pointerEvents: narrowControlsVisible ? 'auto' : 'none',
                }}
                transition={{ duration: 0.22, ease: 'easeOut' }}
            >
                {/* 覆盖控件间的空隙，阻止点击穿透；单独分层以保留控件与背景的混合。 */}
                <div aria-hidden="true" className="absolute inset-0 z-20" />
                <NowPlayingNarrowBottomControls
                    metadata={metadata}
                    handleSeekChange={handleSeekChange}
                    handleSeekStart={handleSeekStart}
                    handleSeekEnd={handleSeekEnd}
                    isShuffling={isShuffling}
                    toggleShuffle={toggleShuffle}
                    playPrev={playPrev}
                    togglePlay={togglePlay}
                    isPlaying={isPlaying}
                    playNext={playNext}
                    toggleRepeat={toggleRepeat}
                    repeatMode={repeatMode}
                    localVolume={localVolume}
                    handleVolumeChange={handleVolumeChange}
                    handleVolumeSeekStart={handleVolumeSeekStart}
                    handleVolumeSeekEnd={handleVolumeSeekEnd}
                />
            </motion.div>
        </motion.div>
    );
}

export function NowPlayingStandardLayout({
    metadata,
    bgArtwork,
    coverScale,
    isPlaying,
    isShuffling,
    toggleShuffle,
    playPrev,
    togglePlay,
    playNext,
    toggleRepeat,
    repeatMode,
    handleSeekChange,
    handleSeekStart,
    handleSeekEnd,
    localVolume,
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
    mainContentWidth,
    coverShellRef,
    controlsRef,
    groupRef,
}: BaseLayoutProps & {
    mainContentWidth: number;
    coverShellRef: RefObject<HTMLDivElement | null>;
    controlsRef: RefObject<HTMLDivElement | null>;
    groupRef: RefObject<HTMLDivElement | null>;
}) {
    const hasSidePanel = mainContentWidth >= 560 && (isQueueOpen || isLyricsOpen);

    // 布局包装层不建立独立堆叠上下文，让控制区直接与播放器背景混合。
    return (
        <motion.div
            key="standard-layout"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.4, ease: [0.32, 0.72, 0, 1] }}
            className="absolute inset-0 flex w-full min-h-0"
        >
            <div
                style={{
                    '--np-title-size': 'clamp(0.9375rem, 2.5vmin, 1.375rem)',
                    '--np-meta-size': 'clamp(0.875rem, 2.25vmin, 1.25rem)',
                } as CSSProperties}
                className={clsx(
                "relative mr-auto flex flex-col items-center justify-center pt-[clamp(0.25rem,1.5vh,1rem)] pb-[clamp(3.5rem,8.6vh,6rem)] transition-[width,padding-left,padding-right] duration-500 ease-[0.32,0.72,0,1]",
                hasSidePanel ? "w-[42.5%] px-[4.4%]" : "w-full px-[clamp(1.5rem,4vw,3.5rem)]"
            )}>
                <div ref={groupRef} className="relative mx-auto grid h-full w-full max-w-116 grid-cols-1 grid-rows-[minmax(0,1fr)_clamp(10.75rem,30vh,17rem)] items-start justify-items-center gap-[clamp(1.25rem,3.6vh,2rem)]">
                    <div className="flex h-full min-h-0 w-full items-center justify-center">
                        <div
                            ref={coverShellRef}
                            className="relative aspect-square h-auto w-auto max-h-full max-w-full shrink-0"
                        >
                            <img
                                src="data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMDAwIiBoZWlnaHQ9IjEwMDAiPjwvc3ZnPg=="
                                alt=""
                                className="invisible block h-auto w-auto max-w-full max-h-full pointer-events-none"
                            />
                            <NowPlayingCover
                                metadata={metadata}
                                artwork={bgArtwork}
                                coverScale={coverScale}
                                isPlaying={isPlaying}
                            />
                        </div>
                    </div>

                    <NowPlayingControlsSection
                        controlsRef={controlsRef}
                        metadata={metadata}
                        marqueeResetToken={marqueeResetToken}
                        onClose={onClose}
                        push={push}
                        toggleFavorite={toggleFavorite}
                        handleSeekChange={handleSeekChange}
                        handleSeekStart={handleSeekStart}
                        handleSeekEnd={handleSeekEnd}
                        isShuffling={isShuffling}
                        toggleShuffle={toggleShuffle}
                        playPrev={playPrev}
                        togglePlay={togglePlay}
                        isPlaying={isPlaying}
                        playNext={playNext}
                        toggleRepeat={toggleRepeat}
                        repeatMode={repeatMode}
                        localVolume={localVolume}
                        handleVolumeChange={handleVolumeChange}
                        handleVolumeSeekStart={handleVolumeSeekStart}
                        handleVolumeSeekEnd={handleVolumeSeekEnd}
                    />
                </div>
            </div>

            <NowPlayingQueuePanel
                isQueueOpen={isQueueOpen}
                queueMounted={queueMounted}
                panelFlipTarget={panelFlipTarget}
                isPanelFlipping={isPanelFlipping}
                onClose={onClose}
                queueScrollToTopSignal={queueScrollToTopSignal}
            />

            <NowPlayingLyricsPanel
                coverShellRef={coverShellRef}
                isLyricsOpen={isLyricsOpen}
                lyricsMounted={lyricsMounted}
                panelFlipTarget={panelFlipTarget}
                isPanelFlipping={isPanelFlipping}
                lyricsDocument={lyricsDocument}
                lyricsPath={lyricsPath}
                lyricsStatus={lyricsStatus}
                onSeek={seek}
            />

        </motion.div>
    );
}
