import { invoke } from '@tauri-apps/api/core';
import { getAppDataDir, getAppCacheDir } from '@/utils/mediaPath';
import type { BackendLyricsData, LyricsDocument, PlaybackSnapshot, SongMetadata } from '@/types';
import type { MixPlan, TrackAnalysis } from '@/features/player/automix/types';
import { parseLyrics } from '@/utils/lyrics/parseLyrics';

async function resolveMetadataCoverPath(metadata?: SongMetadata): Promise<SongMetadata | undefined> {
    if (!metadata?.cover_path) return metadata;
    const isUrl = metadata.cover_path.includes('://');
    const isAbsolutePath = metadata.cover_path.includes(':') || metadata.cover_path.startsWith('/');
    const isWindows = navigator.userAgent.toLowerCase().includes('windows');

    if (!isUrl && !isAbsolutePath) {
        const baseDir = metadata.cover_path.startsWith('cache/')
            ? await getAppCacheDir()
            : await getAppDataDir();
        if (isWindows) {
            const normalizedDir = baseDir.replace(/\//g, '\\').replace(/\\$/, '');
            const normalizedPath = metadata.cover_path.replace(/\//g, '\\').replace(/^\\/, '');
            return { ...metadata, cover_path: `${normalizedDir}\\${normalizedPath}` };
        }
        const normalizedDir = baseDir.replace(/\\/g, '/').replace(/\/$/, '');
        const normalizedPath = metadata.cover_path.replace(/\\/g, '/').replace(/^\//, '');
        return { ...metadata, cover_path: `${normalizedDir}/${normalizedPath}` };
    }
    if (isAbsolutePath && isWindows) {
        return { ...metadata, cover_path: metadata.cover_path.replace(/\//g, '\\') };
    }
    return metadata;
}

export const audioService = {
    // 播放音频 (带元数据用于更新 SMTC)
    play: async (path: string, metadata?: SongMetadata) => {
        const resolvedMetadata = await resolveMetadataCoverPath(metadata);
        return invoke<PlaybackSnapshot>('play_audio', { path, metadata: resolvedMetadata });
    },

    load: async (path: string, metadata?: SongMetadata) => {
        const requestId = await invoke<number>('begin_audio_load');
        const resolvedMetadata = await resolveMetadataCoverPath(metadata);
        return invoke<PlaybackSnapshot>('load_audio', { path, metadata: resolvedMetadata, requestId });
    },

    pause: async (): Promise<PlaybackSnapshot> => invoke('pause_audio'),

    resume: async (): Promise<PlaybackSnapshot> => invoke('resume_audio'),

    // 跳转进度 (秒)
    seek: async (position: number): Promise<number> => invoke('seek_audio', { position }),

    getPlaybackSnapshot: async (): Promise<PlaybackSnapshot> =>
        invoke('get_playback_snapshot'),

    // 设置音量 (0.0 - 1.0)
    setVolume: async (volume: number) => invoke('set_volume', { volume }),

    // 获取当前播放进度 (秒)
    getCurrentTime: async (): Promise<number> => invoke('get_audio_position'),

    // 获取歌词 (嵌入歌词)。后端已解析（SYLT）时 lines 为带时间戳行，
    // 未解析时 lines 为原始文本行，拼接回文本后由统一解析器做 LRC 检测。
    getLyrics: async (path: string): Promise<LyricsDocument> => {
        const data: BackendLyricsData = await invoke('get_lyrics', { path });
        if (!data.has_timestamps && data.lines.length > 0) {
            const rawText = data.lines.map(line => line.text).join('\n');
            return parseLyrics({ rawText, sourcePath: path, offsetMs: data.offset_ms });
        }
        return parseLyrics({ timedLines: data.lines, sourcePath: path, offsetMs: data.offset_ms });
    },

    getRawLyrics: async (path: string): Promise<string | null> => {
        return invoke<string | null>('get_raw_lyrics', { path });
    },

    listAudioOutputs: async (): Promise<AudioOutputInfo[]> =>
        invoke('list_audio_outputs'),

    getAudioOutput: async (): Promise<AudioOutputState> =>
        invoke('get_audio_output'),

    setAudioOutput: async (device: string | null): Promise<void> =>
        invoke('set_audio_output', { device }),

    setReactiveBackgroundEnabled: async (enabled: boolean): Promise<void> =>
        invoke('set_reactive_background_enabled', { enabled }),

    setAutoMixEnabled: async (enabled: boolean): Promise<void> =>
        invoke('set_automix_enabled', { enabled }),

    queueNext: async (
        sessionId: number,
        token: string,
        path: string | null,
        metadata?: SongMetadata,
    ): Promise<boolean> => {
        const resolvedMetadata = await resolveMetadataCoverPath(metadata);
        return invoke<boolean>('queue_next_audio', {
            sessionId,
            token,
            path,
            metadata: resolvedMetadata ?? null,
        });
    },

    setAutoMixPlan: async (sessionId: number, token: string, plan: MixPlan): Promise<boolean> =>
        invoke<boolean>('set_automix_plan', { sessionId, token, plan }),

    confirmAdvance: async (sessionId: number, token: string): Promise<boolean> =>
        invoke<boolean>('confirm_audio_advance', { sessionId, token }),

    analyzeAutoMixTrack: async (
        path: string,
        duration: number,
        role: 'head' | 'tail',
        requestId: number,
        cacheOnly = false,
    ): Promise<TrackAnalysis | null> =>
        invoke<TrackAnalysis | null>('analyze_automix_track', {
            path,
            duration,
            role,
            requestId,
            cacheOnly,
        }),

    cancelAutoMixAnalysis: async (requestId: number): Promise<void> =>
        invoke('cancel_automix_analysis', { requestId }),
};

export interface AudioOutputInfo {
    id: string;
    name: string;
    is_system_default: boolean;
    is_active: boolean;
}

export interface AudioOutputState {
    preference: string | null;
    active_device: string | null;
}
