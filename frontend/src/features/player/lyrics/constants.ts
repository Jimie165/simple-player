import { sidePanelFadeStops } from '@/features/player/now-playing/shared/panelMask';

export const topInsetPx = 12;
export const sideLyricsFocusAlpha = 0.35;
const timedSideLyricsMask = `linear-gradient(to bottom, transparent, black 3.5rem, ${sidePanelFadeStops})`;
export const timedSideLyricsMaskStyle = {
    maskImage: timedSideLyricsMask,
    WebkitMaskImage: timedSideLyricsMask,
};

export const manualResumeFollowDelayMs = 2000;
export const lineSeekSyncToleranceMs = 1000;
export const interludeThresholdMs = 7000;
export const interludeGapOpenDurationMs = 420;
export const interludeNextLineFocusLeadMs = 600;
export const interludeExitCollapseDelayMs = 250;
export const nonInterludeNextLineFocusThresholdMs = 600;
export const nonInterludeNextLineFocusLeadMs = 800;

/** 动画模式逐字歌词换行的最早提前量。 */
export const tightHandoffLeadMs = 1050;
