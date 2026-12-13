import MusicSlider from '@/components/common/MusicSlider';
import { usePlayerStore } from '@/store/usePlayerStore';
import type { SongMetadata } from '@/types';
import { usePlaybackLoadingVisible } from '@/features/player/controls/usePlaybackLoadingVisible';
import { formatTime } from '@/utils/time';
import { NOW_PLAYING_SLIDER_SIZE } from '@/features/player/now-playing/controls/nowPlayingSliderSize';

interface NowPlayingProgressProps {
    metadata: SongMetadata | null;
    onChange: (value: number) => void;
    onMouseDown: () => void;
    onMouseUp: () => void;
    variant: 'standard' | 'narrow';
}

/** 将高频播放进度更新限制在进度条子树内。 */
export default function NowPlayingProgress({
    metadata,
    onChange,
    onMouseDown,
    onMouseUp,
    variant,
}: NowPlayingProgressProps) {
    const currentTime = usePlayerStore(state => state.currentTime);
    const transitioning = usePlayerStore(state => state.autoMixEnabled && state.mixing);
    const loading = usePlaybackLoadingVisible();
    const isNarrow = variant === 'narrow';
    const elapsed = formatTime(currentTime);
    const remaining = `-${formatTime(Math.max(0, Math.floor(metadata?.duration || 0) - Math.floor(currentTime)))}`;

    return (
        <div className="flex flex-col gap-1.5">
            <MusicSlider
                value={currentTime}
                min={0}
                max={metadata?.duration || 0}
                disabled={!metadata}
                dimWhenDisabled={false}
                loading={loading}
                glow={transitioning}
                onChange={onChange}
                onMouseDown={onMouseDown}
                onMouseUp={onMouseUp}
                {...NOW_PLAYING_SLIDER_SIZE}
                // 整条进度条以 plus-lighter 叠加背景；已播放部分合成后约 44% 白，保留背景色调。
                fillColor="bg-white/30"
                className="mix-blend-plus-lighter"
            />
            <div className="grid grid-cols-[1fr_auto_1fr] items-center tabular-nums text-[clamp(0.6875rem,1.45vh,0.8125rem)] font-medium select-none">
                <span className={`col-start-1 row-start-1 text-white mix-blend-plus-lighter ${isNarrow ? 'opacity-50' : 'opacity-40'}`}>
                    {elapsed}
                </span>
                <span
                    aria-hidden={!transitioning}
                    className={`relative col-start-2 row-start-1 justify-self-center text-white mix-blend-plus-lighter transition-[opacity,filter] duration-500 ease-out ${transitioning ? 'opacity-100 blur-[0px]' : 'opacity-0 blur-[2px]'}`}
                >
                    <span className="opacity-45">过渡</span>
                    <span aria-hidden="true" data-active={transitioning} className="smart-mix-shine">
                        过渡
                    </span>
                </span>
                <span className={`col-start-3 row-start-1 text-right text-white mix-blend-plus-lighter ${isNarrow ? 'opacity-50' : 'opacity-40'}`}>
                    {remaining}
                </span>
            </div>
        </div>
    );
}
