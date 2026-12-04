import type React from 'react';
import clsx from 'clsx';
import { formatTime } from '@/utils/time';
import type { SongMetadata } from '@/types';
import { useRangePointerDrag } from '@/hooks/useRangePointerDrag';
import PlaybackLoadingIndicator from '@/features/player/controls/PlaybackLoadingIndicator';
import { usePlaybackLoadingVisible } from '@/features/player/controls/usePlaybackLoadingVisible';

interface PlaybackProgressBarProps {
    mode: 'full' | 'compact' | 'mini';
    isMini: boolean;
    metadata: SongMetadata | null;
    currentTime: number;
    displayCurrentTime: number;
    remainingTime: number;
    progressPercent: number;
    isDragging: boolean;
    handleSeekStart: () => void;
    handleSeekChange: (event: React.ChangeEvent<HTMLInputElement>) => void;
    handleSeekEnd: (event: React.MouseEvent<HTMLInputElement>) => void;
}

export function PlaybackProgressBar({
    isMini,
    metadata,
    currentTime,
    displayCurrentTime,
    remainingTime,
    progressPercent,
    isDragging,
    handleSeekStart,
    handleSeekChange,
    handleSeekEnd,
}: PlaybackProgressBarProps) {
    const pointerDrag = useRangePointerDrag(handleSeekStart, handleSeekEnd);
    const loading = usePlaybackLoadingVisible();
    return (
        <div className={clsx(
            "player-progress relative z-20 col-start-2 col-end-3 row-start-1 -mb-1 flex self-end text-[10px] font-medium text-neutral-500 dark:text-white/50",
            isMini && "hidden"
        )} data-dragging={isDragging || undefined}>
            <div className="playback-progress-interactive group relative flex h-5 flex-1 items-center">
                <span className="pointer-events-none absolute -top-2.5 left-0 text-xs font-medium tabular-nums leading-none text-neutral-700 opacity-0 transition-opacity duration-150 group-hover:opacity-100 dark:text-white/84">
                    {formatTime(displayCurrentTime)}
                </span>
                <span className="pointer-events-none absolute -top-2.5 right-0 text-xs font-medium tabular-nums leading-none text-neutral-700 opacity-0 transition-opacity duration-150 group-hover:opacity-100 dark:text-white/84">
                    -{formatTime(remainingTime)}
                </span>
                {/* 轨道固定 8px 高，静止时用 clip-path 只露出中间 2px/3px；填充由轨道裁切，右端保持平直。 */}
                <div
                    className={clsx(
                        "pointer-events-none absolute inset-x-0 top-1/2 h-2 -translate-y-1/2 overflow-hidden rounded-full bg-black/[0.075] transition-[clip-path] duration-150 dark:bg-white/[0.12]",
                        isDragging
                            ? '[clip-path:inset(0_round_4px)]'
                            : loading
                                ? '[clip-path:inset(3px_0_round_1px)] group-hover:[clip-path:inset(0_round_4px)]'
                                : '[clip-path:inset(2.5px_0_round_1.5px)] group-hover:[clip-path:inset(0_round_4px)]'
                    )}
                >
                    {loading && <PlaybackLoadingIndicator className="text-primary/90" />}
                    <div
                        className={clsx("absolute inset-y-0 left-0 bg-primary/90", loading && 'playback-progress-loading-fill')}
                        style={{ width: `${progressPercent}%` }}
                    />
                </div>
                {metadata && (
                    <input type="range" min="0" max={metadata?.duration || 100} value={currentTime} {...pointerDrag} onChange={handleSeekChange} aria-label="播放进度" className="absolute inset-0 z-20 w-full h-full opacity-0 cursor-pointer touch-none disabled:cursor-default" />
                )}
            </div>
        </div>
    );
}
