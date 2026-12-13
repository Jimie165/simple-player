import clsx from 'clsx';
import { useRangePointerDrag } from '@/hooks/useRangePointerDrag';
import PlaybackLoadingIndicator from '@/features/player/controls/PlaybackLoadingIndicator';

interface MusicSliderProps {
    value: number;
    min: number;
    max: number;
    step?: number;
    disabled?: boolean;
    dimWhenDisabled?: boolean;
    loading?: boolean;
    onChange: (value: number) => void;
    onMouseDown?: () => void;
    onMouseUp?: () => void;
    className?: string;
    // 颜色配置，默认为白色方案（适配沉浸式）
    trackColor?: string;
    fillColor?: string;
    // 允许通过 prop 覆盖默认的高度类
    trackHeightClass?: string;
    hoverHeightClass?: string;
    activeHeightClass?: string;
    thumbClassName?: string;
    /** 填充提亮并向外泛光，用于标示交叉渐变过渡。 */
    glow?: boolean;
}

/**
 * MusicSlider - Apple Music 风格的滑动条
 * 特点：悬停时加粗，不显示滑块圆点 (Thumb)
 */
export default function MusicSlider({
    value, min, max, step = 1, disabled = false, dimWhenDisabled = true, loading = false,
    onChange, onMouseDown, onMouseUp,
    className,
    trackColor = "bg-white/20",
    fillColor = "bg-white/80",
    trackHeightClass = "h-1.5",
    hoverHeightClass = "group-hover:h-2.5",
    activeHeightClass = "group-active:h-3",
    thumbClassName,
    glow = false,
}: MusicSliderProps) {
    const pointerDrag = useRangePointerDrag(onMouseDown, onMouseUp);
    const percent = max > min ? ((value - min) / (max - min)) * 100 : 0;

    return (
        <div className={clsx(
            "playback-progress-interactive relative w-full group flex items-center h-4",
            disabled && !loading && "pointer-events-none cursor-not-allowed",
            disabled && !loading && dimWhenDisabled && "opacity-40",
            className
        )}>
            {/* 泛光：位于会裁剪的轨道之外，才能溢出轨道边缘 */}
            <div
                aria-hidden="true"
                className={clsx(
                    "pointer-events-none absolute left-0 top-1/2 h-1.5 -translate-y-1/2 rounded-full bg-white blur-[6px] transition-opacity duration-700 ease-out",
                    glow && !loading ? "opacity-70" : "opacity-0",
                )}
                style={{ width: `${percent}%` }}
            />
            {/* 轨道 & 填充容器 */}
            <div className={clsx(
                "music-slider-track relative w-full rounded-full overflow-hidden transition-[height,clip-path,background-color] duration-200 ease-out",
                trackHeightClass,
                !disabled && hoverHeightClass,
                !disabled && activeHeightClass,
                trackColor
            )}>
                {/* 填充进度：左端由轨道裁出圆角，右端保持平直 */}
                <div
                    className={clsx(
                        "absolute left-0 top-0 bottom-0 transition-colors duration-700 ease-out",
                        glow ? "bg-white" : fillColor,
                        loading && 'playback-progress-loading-fill'
                    )}
                    style={{ width: `${percent}%` }}
                >
                    {/* 悬停或按住时填充变为纯白 */}
                    <div className="absolute inset-0 bg-white opacity-0 transition-opacity duration-150 ease-out group-hover:opacity-100 group-hover:duration-60 group-active:opacity-100 group-active:duration-60" />
                </div>
                {loading && <PlaybackLoadingIndicator className="text-white/80" />}
            </div>

            {/* 可选：显示自定义滑块 (Thumb) */}
            {thumbClassName && !loading && (
                <div
                    className={clsx("absolute top-1/2 -translate-y-1/2 pointer-events-none transition-[opacity,transform,color]", thumbClassName)}
                    style={{ left: `${percent}%` }}
                >
                    <div className="w-3 h-3 bg-current rounded-full shadow-md -translate-x-1/2" />
                </div>
            )}


            {/* 原生 Input 用于交互 (完全透明) */}
            <input
                type="range"
                min={min}
                max={max}
                step={step}
                value={value}
                disabled={disabled}
                {...pointerDrag}
                onChange={(e) => onChange(Number(e.target.value))}
                className={clsx(
                    "absolute inset-0 w-full h-full opacity-0 z-10 appearance-none touch-none",
                    disabled ? "cursor-not-allowed" : "cursor-pointer"
                )}
            />
        </div>
    );
}
