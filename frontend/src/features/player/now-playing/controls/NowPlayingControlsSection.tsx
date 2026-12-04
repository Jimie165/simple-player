import VolumeIcon from '@/components/common/VolumeIcon';
import NowPlayingStarIcon from '@/features/player/now-playing/controls/NowPlayingStarIcon';
import clsx from 'clsx';
import NowPlayingTransportIcon from '@/features/player/now-playing/controls/NowPlayingTransportIcon';
import NowPlayingToggleIcon from '@/features/player/now-playing/controls/NowPlayingToggleIcon';
import MusicSlider from '@/components/common/MusicSlider';
import { PlayerMenuWrapper } from '@/features/player/now-playing/controls/PlayerMenuButton';
import OverflowMarquee from '@/components/common/OverflowMarquee';
import type { NowPlayingControlsSectionProps } from '@/features/player/now-playing/controls/NowPlayingControlTypes';
import { useNowPlayingNavigation } from '@/features/player/now-playing/controls/useNowPlayingNavigation';
import NowPlayingProgress from '@/features/player/now-playing/controls/NowPlayingProgress';
import { NOW_PLAYING_SLIDER_SIZE } from '@/features/player/now-playing/controls/nowPlayingSliderSize';

export type { NowPlayingControlsSectionProps } from '@/features/player/now-playing/controls/NowPlayingControlTypes';
export { NowPlayingNarrowHeader } from '@/features/player/now-playing/controls/NowPlayingNarrowHeader';
export { NowPlayingNarrowBottomControls } from '@/features/player/now-playing/controls/NowPlayingNarrowBottomControls';

export default function NowPlayingControlsSection({
    controlsRef,
    metadata,
    marqueeResetToken,
    onClose,
    push,
    toggleFavorite,
    handleSeekChange,
    handleSeekStart,
    handleSeekEnd,
    isShuffling,
    toggleShuffle,
    playPrev,
    togglePlay,
    isPlaying,
    playNext,
    toggleRepeat,
    repeatMode,
    localVolume,
    handleVolumeChange,
    handleVolumeSeekStart,
    handleVolumeSeekEnd,
}: NowPlayingControlsSectionProps) {
    const { canNavigate, handleOpenArtist, handleOpenAlbum } = useNowPlayingNavigation({ metadata, onClose, push });

    return (
        <div
            ref={controlsRef}
            className="flex flex-col shrink-0 @container"
            style={{ width: '100%' }}
        >
            <div className="flex items-center justify-between">
                <div className="flex flex-col min-w-0 flex-1 pr-[clamp(0.125rem,0.3vmin,0.25rem)]">
                    <OverflowMarquee
                        resetToken={`title-${marqueeResetToken}-${metadata?.path || metadata?.title || 'empty'}`}
                        behavior="auto-then-hover"
                        className="text-(length:--np-title-size) font-bold text-white leading-tight"
                    >
                        <h1 className="whitespace-nowrap">
                            {metadata?.title || '未播放音乐'}
                        </h1>
                    </OverflowMarquee>
                    <OverflowMarquee
                        resetToken={`meta-${marqueeResetToken}-${metadata?.path || metadata?.artist || 'empty'}`}
                        behavior="auto-then-hover"
                        className="mt-0.5 text-(length:--np-meta-size) font-medium leading-tight text-white opacity-55 mix-blend-plus-lighter"
                        contentClassName="flex w-max items-center gap-1 whitespace-nowrap"
                    >
                        <span
                            onClick={(e) => {
                                e.stopPropagation();
                                handleOpenArtist();
                            }}
                            className={clsx(
                                'transition-colors',
                                canNavigate
                                    ? 'hover:underline hover:opacity-75 active:opacity-50 cursor-pointer'
                                    : 'cursor-default'
                            )}
                            role={canNavigate ? 'button' : undefined}
                        >
                            {metadata?.artist || 'Simple Player'}
                        </span>
                        {metadata?.album && (
                            <>
                                <span>—</span>
                                <span
                                    onClick={(e) => {
                                        e.stopPropagation();
                                        handleOpenAlbum();
                                    }}
                                    className={clsx(
                                        'transition-colors',
                                        canNavigate
                                            ? 'hover:underline hover:opacity-75 active:opacity-50 cursor-pointer'
                                            : 'cursor-default'
                                    )}
                                    role={canNavigate ? 'button' : undefined}
                                >
                                    {metadata.album}
                                </span>
                            </>
                        )}
                    </OverflowMarquee>
                </div>
                <div className="flex shrink-0 items-center gap-[calc(var(--np-meta-button-size)*4/7)] mix-blend-plus-lighter [--np-meta-button-size:min(var(--np-action-icon-size),max(1.75rem,8.5cqw))]">
                    <button
                        onClick={() => {
                            if (metadata && typeof metadata.id === 'number') {
                                void (toggleFavorite(metadata)).catch(console.error);
                            }
                        }}
                        aria-label={metadata?.is_favorite ? '取消收藏' : '收藏'}
                        aria-pressed={Boolean(metadata?.is_favorite)}
                        disabled={!metadata || typeof metadata.id !== 'number'}
                        className={clsx(
                            'size-(--np-meta-button-size) shrink-0 rounded-full flex items-center justify-center text-white',
                            metadata && typeof metadata.id === 'number'
                                ? 'group/favorite cursor-pointer'
                                : 'opacity-30 cursor-default'
                        )}
                    >
                        <NowPlayingStarIcon selected={Boolean(metadata?.is_favorite)} />
                    </button>

                    <PlayerMenuWrapper
                        metadata={metadata}
                        onClose={onClose}
                        sizeClassName="size-(--np-meta-button-size)"
                    />
                </div>
            </div>

            <div className="mt-[clamp(0.875rem,2.1vh,1.375rem)]">
                <NowPlayingProgress
                    metadata={metadata}
                    onChange={handleSeekChange}
                    onMouseDown={handleSeekStart}
                    onMouseUp={handleSeekEnd}
                    variant="standard"
                />
            </div>

            <div className="grid w-full grid-cols-[16%_19.6%_28.8%_19.6%_16%] items-center justify-items-center [--np-transport-icon-size:min(var(--np-icon-size),10cqw)] mt-[clamp(0.75rem,1.85vh,1.5rem)]">
                <button
                    onClick={toggleShuffle}
                    className={clsx(
                        'size-[calc(var(--np-transport-icon-size)*1.5)] shrink-0 flex items-center justify-start justify-self-start rounded-lg transition-opacity text-white mix-blend-plus-lighter group/toggle [&:hover>svg[data-selected=false]]:opacity-60'
                    )}
                >
                    <NowPlayingToggleIcon selected={isShuffling} icon="shuffle" />
                </button>

                <button onClick={playPrev} className="size-[calc(var(--np-transport-icon-size)*1.65)] shrink-0 flex items-center justify-center text-white hover:scale-105 transition-transform">
                    <NowPlayingTransportIcon icon="previous" className="w-[70%] h-[70%]" />
                </button>

                <button
                    onClick={togglePlay}
                    className="shrink-0 size-[calc(var(--np-transport-icon-size)*2.2)] rounded-full bg-transparent text-white flex items-center justify-center hover:scale-105 active:scale-95 transition-transform overflow-hidden"
                >
                    <NowPlayingTransportIcon icon={isPlaying ? 'pause' : 'play'} className={clsx('w-[75%] h-[75%]', !isPlaying && 'ml-[4%]')} />
                </button>

                <button onClick={playNext} className="size-[calc(var(--np-transport-icon-size)*1.65)] shrink-0 flex items-center justify-center text-white hover:scale-105 transition-transform">
                    <NowPlayingTransportIcon icon="next" className="w-[70%] h-[70%]" />
                </button>

                <button
                    onClick={toggleRepeat}
                    className={clsx(
                        'size-[calc(var(--np-transport-icon-size)*1.5)] shrink-0 flex items-center justify-end justify-self-end rounded-lg transition-opacity relative text-white mix-blend-plus-lighter group/toggle [&:hover>svg[data-selected=false]]:opacity-60'
                    )}
                >
                    <NowPlayingToggleIcon selected={repeatMode !== 'off'} icon="repeat" repeatOne={repeatMode === 'one'} />
                </button>
            </div>

            <div data-player-volume className="flex items-center gap-3 mt-[clamp(1.125rem,2.8vh,2.375rem)] mix-blend-plus-lighter">
                <VolumeIcon
                    volume={localVolume}
                    className="text-white/40 text-[calc(var(--np-icon-size)*0.7)]"
                />
                <MusicSlider
                    value={localVolume}
                    min={0}
                    max={100}
                    onChange={handleVolumeChange}
                    onMouseDown={handleVolumeSeekStart}
                    onMouseUp={handleVolumeSeekEnd}
                    {...NOW_PLAYING_SLIDER_SIZE}
                    fillColor="bg-white/30"
                    className="flex-1"
                />
                <VolumeIcon className="text-white/40 text-[calc(var(--np-icon-size)*0.7)]" />
            </div>
        </div>
    );
}
