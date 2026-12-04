import clsx from 'clsx';
import { useEffect, useId, useState } from 'react';
import { LayoutGroup } from 'framer-motion';
import { MdHomeFilled, MdLibraryMusic, MdVideoLibrary, MdFeaturedPlayList, MdFavorite, MdQueueMusic, MdSettings, MdSearch } from 'react-icons/md';
import SidebarHeader from '@/components/layout/sidebar/SidebarHeader';
import SidebarNavButton from '@/components/layout/sidebar/SidebarNavButton';
import type { NavItem } from '@/components/layout/sidebar/SidebarNavButton';
import { useNavigationStore } from '@/store/useNavigationStore';
import { useLibraryStore } from '@/store/useLibraryStore';
import { useSelectionStore } from '@/store/useSelectionStore';
import { libraryService } from '@/services/libraryService';
import type { Playlist } from '@/types';

interface SidebarProps {
    activeId: string;
    onNavigate: (id: string) => void;
    collapsed: boolean;
    onToggle: () => void;
    canGoBack: boolean;
    onBack: () => void;
    isOverlay?: boolean;
    onRequestClose?: () => void;
}

export const SIDEBAR_COLLAPSED_WIDTH = 64;
export const SIDEBAR_EXPANDED_WIDTH = 224;

const navItems: NavItem[] = [
    { id: 'search', icon: MdSearch, label: '搜索' },
    { id: 'home', icon: MdHomeFilled, label: '主页' },
    { id: 'library', icon: MdLibraryMusic, label: '音乐库' },
    { id: 'videos', icon: MdVideoLibrary, label: '视频库' },
];

function SidebarSectionLabel({ collapsed, children }: { collapsed: boolean; children: string }) {
    return (
        <div
            aria-hidden={collapsed}
            className={clsx(
                "relative flex items-end overflow-hidden px-5 pb-1 transition-[height] duration-250 ease-[cubic-bezier(0.2,0,0,1)]",
                collapsed ? "h-4" : "h-8"
            )}
        >
            <span
                className={clsx(
                    "whitespace-nowrap text-[12px] font-semibold text-on-surface-variant transition-opacity duration-150",
                    collapsed && "opacity-0"
                )}
            >
                {children}
            </span>
            <span
                aria-hidden="true"
                className={clsx(
                    "absolute inset-x-3 top-1/2 border-t border-black/6 dark:border-white/6 transition-opacity duration-150",
                    !collapsed && "opacity-0"
                )}
            />
        </div>
    );
}

export default function Sidebar({
    activeId,
    onNavigate,
    collapsed,
    onToggle,
    canGoBack,
    onBack,
    isOverlay = false,
    onRequestClose
}: SidebarProps) {
    const animationId = useId();
    const activePlaylistDetail = useNavigationStore((state) => state.activePlaylistDetail);
    const openPlaylistDetail = useNavigationStore((state) => state.openPlaylistDetail);
    const playlistVersion = useLibraryStore((state) => state.playlistVersion);
    const [userPlaylists, setUserPlaylists] = useState<Playlist[]>([]);

    useEffect(() => {
        let cancelled = false;
        void libraryService
            .getPlaylists()
            .then((list) => {
                if (!cancelled) {
                    setUserPlaylists([...list].sort((a, b) => a.name.localeCompare(b.name, 'zh-Hans-CN')));
                }
            })
            .catch(() => {});
        return () => {
            cancelled = true;
        };
    }, [playlistVersion]);

    const handleNavigate = (id: string) => {
        onNavigate(id);
        if (isOverlay) {
            onRequestClose?.();
        }
    };

    const handleOpenPlaylist = (id: number | 'favorites', name: string) => {
        if (!(activeId === 'playlists' && activePlaylistDetail?.id === id)) {
            openPlaylistDetail({ id, name });
            useSelectionStore.getState().clearSelection();
        }
        if (isOverlay) {
            onRequestClose?.();
        }
    };

    const visualWidth = collapsed ? "w-16" : "w-56";

    return (
        // 1. Floating Frosted Sidebar (flush with left edge, lets horizontal shelves scroll underneath)
        <div
            className={clsx(
                "absolute left-0 top-0 bottom-0 shrink-0 h-full",
                isOverlay && !collapsed ? 'z-97' : 'z-80',
                "transition-[width] duration-300 ease-[cubic-bezier(0.2,0,0,1)]",
                visualWidth
            )}
        >
            {/* 2. Visual Sidebar Container */}
            <div
                style={{
                    backgroundColor: 'var(--content-glass-background)',
                    backdropFilter: 'saturate(220%) blur(16px)',
                    WebkitBackdropFilter: 'saturate(220%) blur(16px)',
                    borderRight: '1px solid var(--content-glass-edge)',
                }}
                className={clsx(
                    "relative flex flex-col h-full w-full overflow-hidden transition-all duration-300 ease-[cubic-bezier(0.2,0,0,1)]",
                    "py-2",
                    isOverlay && !collapsed && "shadow-2xl"
                )}
            >
                <div
                    aria-hidden
                    className={clsx("pointer-events-none absolute inset-0 opacity-0", isOverlay && !collapsed && "dark:opacity-100")}
                    style={{
                        backgroundImage:
                            'linear-gradient(180deg, color-mix(in srgb, var(--md-sys-color-primary) 12%, transparent) 0%, color-mix(in srgb, var(--md-sys-color-primary) 7%, transparent) 38%, transparent 100%)'
                    }}
                />
                {/* 3. Inner Fixed Content (always 224px to prevent wrapping) */}
                <LayoutGroup id={animationId}>
                <div className="relative z-10 w-56 flex flex-col flex-1 h-full min-h-0">

                    {/* Header */}
                    <div className="flex flex-col gap-0.5 pb-2 shrink-0">
                        <SidebarHeader
                            collapsed={collapsed}
                            onToggle={onToggle}
                            canGoBack={canGoBack}
                            onBack={onBack}
                        />
                    </div>

                    {/* Navigation */}
                    <div className="flex flex-col flex-1 min-h-0 overflow-y-auto overflow-x-hidden scrollbar-hide py-1">
                        {navItems.map((item) => (
                            <SidebarNavButton
                                key={item.id}
                                item={item}
                                isActive={activeId === item.id}
                                collapsed={collapsed}
                                isOverlay={isOverlay}
                                onClick={() => handleNavigate(item.id)}
                            />
                        ))}

                        {/* Playlists Section */}
                        <SidebarSectionLabel collapsed={collapsed}>播放列表</SidebarSectionLabel>
                        <SidebarNavButton
                            item={{ id: 'playlists', icon: MdFeaturedPlayList, label: '所有播放列表' }}
                            isActive={activeId === 'playlists' && activePlaylistDetail === null}
                            collapsed={collapsed}
                            isOverlay={isOverlay}
                            onClick={() => handleNavigate('playlists')}
                        />
                        <SidebarNavButton
                            item={{ id: 'playlist-favorites', icon: MdFavorite, label: '喜爱歌曲' }}
                            isActive={activeId === 'playlists' && activePlaylistDetail?.id === 'favorites'}
                            collapsed={collapsed}
                            isOverlay={isOverlay}
                            onClick={() => handleOpenPlaylist('favorites', '喜爱歌曲')}
                        />
                        {!collapsed && userPlaylists.length > 0 && (
                            <div className="flex flex-col">
                                {userPlaylists.map((playlist) => (
                                    <SidebarNavButton
                                        key={playlist.id}
                                        item={{ id: `playlist-${playlist.id}`, icon: MdQueueMusic, label: playlist.name }}
                                        isActive={activeId === 'playlists' && activePlaylistDetail?.id === playlist.id}
                                        collapsed={collapsed}
                                        isOverlay={isOverlay}
                                        onClick={() => handleOpenPlaylist(playlist.id, playlist.name)}
                                    />
                                ))}
                            </div>
                        )}
                    </div>

                    {/* Settings */}
                    <div className="mb-2 shrink-0">
                        <SidebarNavButton
                            isBottom
                            item={{ id: 'settings', icon: MdSettings, label: '设置' }}
                            isActive={activeId === 'settings'}
                            collapsed={collapsed}
                            isOverlay={isOverlay}
                            onClick={() => handleNavigate('settings')}
                        />
                    </div>
                </div>
                </LayoutGroup>
            </div>
        </div>
    );
}
