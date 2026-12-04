import clsx from 'clsx';
import NowPlayingTransportIcon from '@/features/player/now-playing/controls/NowPlayingTransportIcon';
import NowPlayingToggleIcon from '@/features/player/now-playing/controls/NowPlayingToggleIcon';
import VolumeIcon from '@/components/common/VolumeIcon';
import MusicSlider from '@/components/common/MusicSlider';
import type { NowPlayingControlsSectionProps } from '@/features/player/now-playing/controls/NowPlayingControlTypes';
import NowPlayingProgress from '@/features/player/now-playing/controls/NowPlayingProgress';
import { NOW_PLAYING_SLIDER_SIZE } from '@/features/player/now-playing/controls/nowPlayingSliderSize';

export function NowPlayingNarrowBottomControls({
    metadata,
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
}: Pick<NowPlayingControlsSectionProps,
    'metadata' |
    'handleSeekChange' |
    'handleSeekStart' |
    'handleSeekEnd' |
    'isShuffling' |
    'toggleShuffle' |
    'playPrev' |
    'togglePlay' |
    'isPlaying' |
    'playNext' |
    'toggleRepeat' |
    'repeatMode' |
    'localVolume' |
    'handleVolumeChange' |
    'handleVolumeSeekStart' |
    'handleVolumeSeekEnd'
>) {
    return (
        <div className="flex flex-col gap-6">
            <div className="relative z-30 mix-blend-plus-lighter">
                <NowPlayingProgress
                    metadata={metadata}
                    onChange={handleSeekChange}
                    onMouseDown={handleSeekStart}
                    onMouseUp={handleSeekEnd}
                    variant="narrow"
                />
            </div>

            <div className="flex items-center justify-between w-full">
                <button
                    onClick={toggleShuffle}
                    className={clsx(
                        'relative z-30 size-[calc(var(--np-icon-size)*1.5)] shrink-0 flex items-center justify-start rounded-lg transition-opacity text-white mix-blend-plus-lighter group/toggle [&:hover>svg[data-selected=false]]:opacity-60'
                    )}
                >
                    <NowPlayingToggleIcon selected={isShuffling} icon="shuffle" />
                </button>

                <button onClick={playPrev} className="relative z-30 size-[calc(var(--np-icon-size)*1.65)] shrink-0 flex items-center justify-center text-white hover:scale-105 transition-transform">
                    <NowPlayingTransportIcon icon="previous" className="size-[70%]" />
                </button>

                <button
                    onClick={togglePlay}
                    className="relative z-30 shrink-0 size-[calc(var(--np-icon-size)*2.2)] rounded-full bg-transparent text-white flex items-center justify-center hover:scale-105 active:scale-95 transition-transform overflow-hidden"
                >
                    <NowPlayingTransportIcon icon={isPlaying ? 'pause' : 'play'} className={clsx('size-3/4', !isPlaying && 'ml-[4%]')} />
                </button>

                <button onClick={playNext} className="relative z-30 size-[calc(var(--np-icon-size)*1.65)] shrink-0 flex items-center justify-center text-white hover:scale-105 transition-transform">
                    <NowPlayingTransportIcon icon="next" className="size-[70%]" />
                </button>

                <button
                    onClick={toggleRepeat}
                    className={clsx(
                        'z-30 size-[calc(var(--np-icon-size)*1.5)] shrink-0 flex items-center justify-end rounded-lg transition-opacity relative text-white mix-blend-plus-lighter group/toggle [&:hover>svg[data-selected=false]]:opacity-60'
                    )}
                >
                    <NowPlayingToggleIcon selected={repeatMode !== 'off'} icon="repeat" repeatOne={repeatMode === 'one'} />
                </button>
            </div>

            <div className="relative z-30 flex items-center gap-4 mt-1 mix-blend-plus-lighter">
                <VolumeIcon volume={localVolume} className="text-white/50 text-[length:calc(var(--np-icon-size)*0.7)]" />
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
                <VolumeIcon className="text-white/50 text-[length:calc(var(--np-icon-size)*0.7)]" />
            </div>
        </div>
    );
}
