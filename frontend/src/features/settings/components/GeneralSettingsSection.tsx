import { useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { MdRefresh } from 'react-icons/md';
import clsx from 'clsx';
import { toast } from 'react-hot-toast';

import {
    SettingsGroup,
    SettingsRow,
    SettingsSegmented,
    SettingsSwitch,
} from '@/features/settings/components/SettingsControls';
import { libraryService } from '@/services/libraryService';
import { useLibraryStore } from '@/store/useLibraryStore';
import { usePlayerStore } from '@/store/usePlayerStore';
import { useVideoStore } from '@/store/useVideoStore';
import { isAutoMixPlatformSupported } from '@/features/player/automix/platform';

export default function GeneralSettingsSection() {
    const autoMixEnabled = usePlayerStore((s) => s.autoMixEnabled);
    const setAutoMixEnabled = usePlayerStore((s) => s.setAutoMixEnabled);
    const autoMixMode = usePlayerStore((s) => s.autoMixMode);
    const setAutoMixMode = usePlayerStore((s) => s.setAutoMixMode);
    const triggerLibraryUpdate = useLibraryStore((s) => s.triggerLibraryUpdate);
    const refreshFavorites = useLibraryStore((s) => s.refreshFavorites);
    const refreshRecentHistory = useLibraryStore((s) => s.refreshRecentHistory);
    const fetchVideos = useVideoStore((s) => s.fetchVideos);
    const fetchVideoFolders = useVideoStore((s) => s.fetchVideoFolders);
    const [isRefreshingMusic, setIsRefreshingMusic] = useState(false);
    const [isRefreshingVideo, setIsRefreshingVideo] = useState(false);

    const handleRefreshMusicLibrary = async () => {
        if (isRefreshingMusic) return;
        setIsRefreshingMusic(true);
        try {
            await libraryService.refreshLibrary();
            triggerLibraryUpdate();
            await refreshFavorites();
            await refreshRecentHistory();
            toast.success('音乐库已刷新', { id: 'refresh-music-library' });
        } catch (error) {
            console.error('Failed to refresh music library', error);
            const message = typeof error === 'string' ? error : error instanceof Error ? error.message : '刷新音乐库失败';
            toast.error(message || '刷新音乐库失败', { id: 'refresh-music-library' });
        } finally {
            setTimeout(() => setIsRefreshingMusic(false), 800);
        }
    };

    const handleRefreshVideoLibrary = async () => {
        if (isRefreshingVideo) return;
        setIsRefreshingVideo(true);
        try {
            await libraryService.refreshVideoLibrary();
            await fetchVideos();
            await fetchVideoFolders();
            toast.success('视频库已刷新', { id: 'refresh-video-library' });
        } catch (error) {
            console.error('Failed to refresh video library', error);
            const message = typeof error === 'string' ? error : error instanceof Error ? error.message : '刷新视频库失败';
            toast.error(message || '刷新视频库失败', { id: 'refresh-video-library' });
        } finally {
            setTimeout(() => setIsRefreshingVideo(false), 800);
        }
    };

    const autoMixSupported = isAutoMixPlatformSupported();

    return (
        <>
            {autoMixSupported && (
                <SettingsGroup title="播放">
                    <SettingsRow label="智能混音">
                        <SettingsSwitch label="智能混音" checked={autoMixEnabled} onChange={setAutoMixEnabled} />
                    </SettingsRow>
                    <AnimatePresence initial={false}>
                        {autoMixEnabled && (
                            <motion.div
                                key="automix-style"
                                initial={{ height: 0, opacity: 0 }}
                                animate={{ height: 'auto', opacity: 1 }}
                                exit={{ height: 0, opacity: 0 }}
                                transition={{ duration: 0.22, ease: 'easeInOut' }}
                                className="overflow-hidden"
                            >
                                <SettingsRow
                                    label="混音风格"
                                    description={
                                        {
                                            conservative: '优先保留演唱和自然收尾',
                                            standard: '兼顾歌曲完整性与衔接效果',
                                            aggressive: '允许跳过或遮盖人声，优先连续混音',
                                        }[autoMixMode]
                                    }
                                >
                                    <SettingsSegmented
                                        label="混音风格"
                                        value={autoMixMode}
                                        onChange={setAutoMixMode}
                                        options={[
                                            { value: 'conservative', label: '保守' },
                                            { value: 'standard', label: '标准' },
                                            { value: 'aggressive', label: '激进' },
                                        ]}
                                    />
                                </SettingsRow>
                            </motion.div>
                        )}
                    </AnimatePresence>
                </SettingsGroup>
            )}
            <SettingsGroup title="资料库">
            <SettingsRow label="刷新音乐库" description="重新扫描音乐文件夹并更新元数据">
                <button
                    onClick={() => { void handleRefreshMusicLibrary().catch(console.error); }}
                    disabled={isRefreshingMusic}
                    className="settings-control flex items-center gap-1.5 rounded-md px-3 py-1 text-[13px] font-medium text-on-surface transition-transform active:scale-[0.97] disabled:cursor-wait disabled:text-on-surface-variant"
                >
                    <MdRefresh className={clsx('text-base', isRefreshingMusic && 'animate-spin')} />
                    {isRefreshingMusic ? '刷新中…' : '刷新'}
                </button>
            </SettingsRow>
            <SettingsRow label="刷新视频库" description="重新扫描视频文件夹并更新缩略图">
                <button
                    onClick={() => { void handleRefreshVideoLibrary().catch(console.error); }}
                    disabled={isRefreshingVideo}
                    className="settings-control flex items-center gap-1.5 rounded-md px-3 py-1 text-[13px] font-medium text-on-surface transition-transform active:scale-[0.97] disabled:cursor-wait disabled:text-on-surface-variant"
                >
                    <MdRefresh className={clsx('text-base', isRefreshingVideo && 'animate-spin')} />
                    {isRefreshingVideo ? '刷新中…' : '刷新'}
                </button>
            </SettingsRow>
            </SettingsGroup>
        </>
    );
}
