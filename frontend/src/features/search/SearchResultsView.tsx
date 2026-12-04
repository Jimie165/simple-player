import { startTransition, useEffect, useId, useMemo, useState } from 'react';
import type { FormEvent } from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import clsx from 'clsx';
import { MdClose, MdSearch } from 'react-icons/md';
import type { SongMetadata } from '@/types';
import type { VideoMetadata } from '@/types/video';
import { libraryService } from '@/services/libraryService';
import PageContainer from '@/components/layout/PageContainer';
import SongListView from '@/features/library/components/SongListView';
import type { ArtistData } from '@/features/library/components/ArtistGridView';
import type { AlbumData } from '@/features/library/components/AlbumGridView';
import CoverImage from '@/components/common/CoverImage';
import SharedCover from '@/components/common/SharedCover';
import CardPlayButton from '@/components/common/CardPlayButton';
import HorizontalShelf from '@/components/common/HorizontalShelf';
import SectionChevron from '@/components/common/SectionChevron';
import SongCoverOverlay from '@/components/common/SongCoverOverlay';
import SmartMusicContextMenu from '@/components/common/SmartMusicContextMenu';
import MusicContextMenu from '@/components/common/MusicContextMenu';
import { usePlaybackActions } from '@/hooks/playback/usePlaybackActions';
import { albumRecentItem } from '@/utils/musicItemUtils';
import { artistRecentItem } from '@/utils/recentCollections';
import { useNavigationStore } from '@/store/useNavigationStore';
import { useThemeStore } from '@/store/useThemeStore';
import { getDetailMotion } from '@/utils/viewTransition';
import { usePlayerStore } from '@/store/usePlayerStore';
import { useLibraryStore } from '@/store/useLibraryStore';
import { formatTime } from '@/utils/time';
import { buildAlbums } from '@/features/library/utils/grouping';
import '@/features/search/SearchResults.css';

interface SearchResultsViewProps {
    query: string;
}

type SearchSection = 'all' | 'top' | 'artists' | 'albums' | 'songs' | 'videos';
type TopSearchResult =
    | { kind: 'artist'; item: ArtistData }
    | { kind: 'album'; item: AlbumData }
    | { kind: 'song'; item: SongMetadata };

const sectionNames: Record<SearchSection, string> = {
    all: '全部',
    top: '最佳结果',
    artists: '艺人',
    albums: '专辑',
    songs: '歌曲',
    videos: '视频',
};

const getNow = () => Date.now();

const normalize = (value: string) =>
    value.normalize('NFKC').toLocaleLowerCase().replace(/[\s\p{P}\p{S}]/gu, '');

function rankLocalResults(
    query: string,
    artists: ArtistData[],
    albums: AlbumData[],
    songs: SongMetadata[],
): TopSearchResult[] {
    const keyword = normalize(query);
    const match = (name: string) => {
        const value = normalize(name);
        return value === keyword ? 3 : value.startsWith(keyword) ? 2 : value.includes(keyword) ? 1 : 0;
    };
    const candidates: TopSearchResult[] = [
        ...artists.slice(0, 6).map((item) => ({ kind: 'artist' as const, item })),
        ...songs.slice(0, 12).map((item) => ({ kind: 'song' as const, item })),
        ...albums.slice(0, 6).map((item) => ({ kind: 'album' as const, item })),
    ];
    return candidates
        .map((result, order) => ({
            result,
            order,
            score: match(result.kind === 'song' ? result.item.title : result.item.name),
        }))
        .sort(
            (a, b) =>
                b.score - a.score ||
                Number(b.result.kind === 'song') - Number(a.result.kind === 'song') ||
                a.order - b.order,
        )
        .map(({ result }) => result);
}

export default function SearchResultsView({ query: initialQuery }: SearchResultsViewProps) {
    const searchId = useId();
    const reducedMotion = useReducedMotion();
    const searchTransition = reducedMotion
        ? { duration: 0 }
        : { type: 'spring' as const, stiffness: 360, damping: 34 };

    const [inputQuery, setInputQuery] = useState(initialQuery);
    const [activeQuery, setActiveQuery] = useState(initialQuery.trim());
    const [resultsReady, setResultsReady] = useState(Boolean(initialQuery.trim()));
    const [results, setResults] = useState<SongMetadata[]>([]);
    const [videoResults, setVideoResults] = useState<VideoMetadata[]>([]);
    const [completedQuery, setCompletedQuery] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);

    const loading = Boolean(activeQuery) && completedQuery !== activeQuery;

    const { pausePlayback, playSong, playList } = usePlaybackActions();
    const { push, navigate, currentTab } = useNavigationStore();
    const moreTransitionsEnabled = useThemeStore((state) => state.moreTransitionsEnabled);
    const detailMotion = getDetailMotion(undefined, undefined, moreTransitionsEnabled);
    const section: SearchSection =
        currentTab === 'top' ||
        currentTab === 'artists' ||
        currentTab === 'albums' ||
        currentTab === 'songs' ||
        currentTab === 'videos'
            ? currentTab
            : 'all';
    const setVideoMode = usePlayerStore((s) => s.setVideoMode);
    const setVideoMetadata = usePlayerStore((s) => s.setVideoMetadata);
    const setVideoQueue = usePlayerStore((s) => s.setVideoQueue);
    const addToRecent = useLibraryStore((s) => s.addToRecent);

    useEffect(() => {
        let isCancelled = false;
        // eslint-disable-next-line react-hooks/set-state-in-effect -- 搜索词变化前重置已完成标记
        setCompletedQuery(null);

        const performSearch = async () => {
            if (!activeQuery) {
                setResults([]);
                setVideoResults([]);
                setError(null);
                return;
            }

            setError(null);
            try {
                const [songs, videos] = await Promise.all([
                    libraryService.search(activeQuery),
                    libraryService.searchVideos(activeQuery),
                ]);

                if (!isCancelled) {
                    startTransition(() => {
                        setResults(songs);
                        setVideoResults(videos);
                        setCompletedQuery(activeQuery);
                    });
                }
            } catch (err) {
                if (!isCancelled) {
                    console.error('Search failed:', err);
                    startTransition(() => {
                        setError('搜索失败，请稍后重试');
                        setCompletedQuery(activeQuery);
                    });
                }
            }
        };

        void performSearch();
        return () => {
            isCancelled = true;
        };
    }, [activeQuery]);

    const { matchingArtists, matchingAlbums, matchingSongs } = useMemo(() => {
        const lowerQuery = activeQuery.toLowerCase();
        const artistMap = new Map<string, SongMetadata[]>();
        const matchedSongs: SongMetadata[] = [];

        results.forEach((song) => {
            const matchTitle = song.title && song.title.toLowerCase().includes(lowerQuery);
            const matchArtist = song.artist && song.artist.toLowerCase().includes(lowerQuery);
            const matchAlbum = song.album && song.album.toLowerCase().includes(lowerQuery);

            if (matchTitle || matchArtist || matchAlbum) {
                matchedSongs.push(song);
            }

            if (song.artist) {
                const artistKey = song.artist;
                if (!artistMap.has(artistKey)) artistMap.set(artistKey, []);
                artistMap.get(artistKey)?.push(song);
            }
        });

        const artistsList: ArtistData[] = [];
        artistMap.forEach((songs, name) => {
            if (name.toLowerCase().includes(lowerQuery)) {
                const coverSong = songs.find((s) => s.cover_path) || songs[0];
                const albumSet = new Set(songs.map((s) => s.album || '未知专辑'));
                artistsList.push({
                    name,
                    cover: coverSong?.cover_path || null,
                    count: songs.length,
                    albumCount: albumSet.size,
                    songs,
                });
            }
        });

        const albumsList: AlbumData[] = buildAlbums(results, 'name').filter((album) =>
            album.name.toLowerCase().includes(lowerQuery),
        );

        return {
            matchingArtists: artistsList,
            matchingAlbums: albumsList,
            matchingSongs: matchedSongs,
        };
    }, [results, activeQuery]);

    const topResults = useMemo(
        () => rankLocalResults(activeQuery, matchingArtists, matchingAlbums, matchingSongs),
        [activeQuery, matchingArtists, matchingAlbums, matchingSongs],
    );

    useEffect(() => {
        if (!activeQuery || resultsReady) return;
        const timer = window.setTimeout(() => setResultsReady(true), reducedMotion ? 0 : 280);
        return () => window.clearTimeout(timer);
    }, [activeQuery, resultsReady, reducedMotion]);

    const submitSearch = (event: FormEvent) => {
        event.preventDefault();
        const trimmed = inputQuery.trim();
        if (!trimmed) return;
        if (!activeQuery && !reducedMotion) {
            setResultsReady(false);
        }
        setActiveQuery(trimmed);
        navigate('search', 'all', trimmed);
    };

    const clearSearch = () => {
        setInputQuery('');
        setActiveQuery('');
        setResultsReady(false);
        navigate('search', 'all', '');
    };

    const openArtist = (artist: ArtistData) => {
        push({ type: 'artist_detail', data: artist });
    };

    const openAlbum = (album: AlbumData) => {
        push({ type: 'album_detail', data: album });
    };

    const playArtist = (artist: ArtistData) => {
        if (artist.songs.length > 0) {
            void playList({
                songs: artist.songs,
                options: { recentItem: artistRecentItem(artist.name, artist.songs, artist.cover) },
                context: { type: 'artist_detail', name: artist.name, id: artist.name },
            }).catch(console.error);
        }
    };

    const playAlbum = (album: AlbumData) => {
        if (album.songs.length > 0) {
            void playList({
                songs: album.songs,
                options: { recentItem: albumRecentItem(album.name, album.artist, album.songs, album.cover_path) },
                context: { type: 'album_detail', name: album.name, id: album.name },
            }).catch(console.error);
        }
    };

    const playMatchedSong = (index: number) => {
        const song = matchingSongs[index];
        if (!song) return;
        void playSong({
            song,
            index,
            playlist: matchingSongs,
            context: { type: 'search', name: `搜索: ${activeQuery}` },
        });
    };

    const playVideo = (video: VideoMetadata, index: number) => {
        const queue: SongMetadata[] = videoResults.map((v) => ({
            title: v.title,
            artist: '视频',
            album: '',
            duration: v.duration,
            path: v.path,
            cover_path: v.thumbnail_path,
        }));
        setVideoQueue(queue, index);
        setVideoMetadata(queue[index]);
        setVideoMode(true);
        if (usePlayerStore.getState().isPlaying) {
            void pausePlayback();
        }
        usePlayerStore.getState().setMediaKind('video');
        addToRecent({
            id: video.path,
            type: 'video',
            title: video.title,
            description: formatTime(video.duration),
            cover: null,
            cover_path: video.thumbnail_path,
            path: video.path,
            lastPlayed: getNow(),
        });
    };

    const renderSearchForm = (pinned: boolean) => (
        <motion.form
            layoutId={`${searchId}-search`}
            transition={searchTransition}
            onLayoutAnimationComplete={() => {
                if (pinned && !resultsReady) setResultsReady(true);
            }}
            onSubmit={submitSearch}
            data-tauri-drag-region="false"
            style={{ borderRadius: pinned ? 19 : 14 }}
            className={clsx(
                'flex w-full items-center overflow-hidden border border-black/8 dark:border-white/10 bg-surface-container-lowest dark:bg-surface-container-high transition-shadow focus-within:ring-[3px] focus-within:ring-primary/35 focus-within:border-primary/40',
                pinned ? 'h-9.5 max-w-156.5 px-3.5' : 'mx-auto max-w-2xl px-4 py-3',
            )}
        >
            <motion.div
                layout="position"
                transition={searchTransition}
                className={clsx('flex min-w-0 flex-1 items-center', pinned ? 'gap-2' : 'gap-3')}
            >
                <MdSearch
                    aria-hidden="true"
                    className={clsx('shrink-0 text-on-surface-variant', pinned ? 'text-[18px]' : 'text-xl')}
                />
                <input
                    autoFocus={!pinned}
                    value={inputQuery}
                    onChange={(event) => setInputQuery(event.target.value)}
                    aria-label="搜索本地音乐与视频"
                    placeholder="搜索歌曲、艺人、专辑或视频"
                    maxLength={150}
                    className={clsx(
                        'min-w-0 flex-1 bg-transparent text-on-surface outline-none placeholder:text-on-surface-variant/65',
                        pinned ? 'text-[13.5px] leading-4' : 'text-base',
                    )}
                />
                {inputQuery && (
                    <button
                        type="button"
                        aria-label="清空搜索"
                        onClick={clearSearch}
                        className="grid size-5 shrink-0 place-items-center rounded-full bg-on-surface/15 text-[13px] text-on-surface hover:bg-on-surface/25 transition-colors"
                    >
                        <MdClose />
                    </button>
                )}
            </motion.div>
        </motion.form>
    );

    const hasResults =
        matchingArtists.length > 0 ||
        matchingAlbums.length > 0 ||
        matchingSongs.length > 0 ||
        videoResults.length > 0;

    const songColumns = useMemo(() => {
        const list = matchingSongs.slice(0, 24);
        return Array.from({ length: Math.ceil(list.length / 3) }, (_, colIndex) =>
            list.slice(colIndex * 3, colIndex * 3 + 3),
        );
    }, [matchingSongs]);

    const heading = (target: Exclude<SearchSection, 'all'>, expandable: boolean) => (
        <h2>
            {expandable ? (
                <button type="button" onClick={() => navigate('search', target, activeQuery)}>
                    <span>{sectionNames[target]}</span>
                    <SectionChevron />
                </button>
            ) : (
                sectionNames[target]
            )}
        </h2>
    );

    const renderArtistCard = (artist: ArtistData) => (
        <article key={artist.name} className="search-artist">
            <SharedCover data-shelf-cover className="search-portrait">
                <CoverImage
                    src={artist.cover}
                    className="absolute inset-0 size-full"
                />
                <button
                    type="button"
                    aria-label={`前往艺人 ${artist.name}`}
                    onClick={() => openArtist(artist)}
                    className="absolute inset-0 rounded-full"
                />
            </SharedCover>
            <button
                type="button"
                className="search-artist-name"
                onClick={() => openArtist(artist)}
            >
                {artist.name}
            </button>
        </article>
    );

    const renderAlbumCard = (album: AlbumData) => (
        <article key={`${album.name}-${album.artist}`} data-music-context-target className="search-album-card">
            <SharedCover
                data-shelf-cover
                className="group/cover aspect-square w-full rounded-2xl shadow-sm bg-neutral-200 dark:bg-neutral-800 overflow-hidden relative border border-black/5 dark:border-white/5"
            >
                <CoverImage
                    src={album.cover}
                    className="absolute inset-0 w-full h-full"
                    iconClassName="text-6xl opacity-50"
                />
                <button
                    type="button"
                    aria-label={`前往专辑 ${album.name}`}
                    className="absolute inset-0 focus-visible:outline-primary focus-visible:outline-offset-[-3px]"
                    onClick={() => openAlbum(album)}
                />
                <div className="absolute inset-0 pointer-events-none bg-black/20 opacity-0 group-hover/cover:opacity-100 group-focus-within/cover:opacity-100 transition-opacity" />
                <div className="pointer-events-none opacity-0 group-hover/cover:pointer-events-auto group-hover/cover:opacity-100 group-focus-within/cover:pointer-events-auto group-focus-within/cover:opacity-100 transition-opacity">
                    <CardPlayButton variant="cover" onClick={() => playAlbum(album)} />
                    <MusicContextMenu
                        className="absolute bottom-3 right-3"
                        variant="cover"
                        tooltipText="更多"
                        type="album"
                        hideSelect
                        onPlay={() => playAlbum(album)}
                        onShowAlbum={() => openAlbum(album)}
                    />
                </div>
            </SharedCover>
            <button
                type="button"
                onClick={() => openAlbum(album)}
                className="search-album-card-name"
            >
                {album.name}
            </button>
            <span className="search-secondary">{album.artist}</span>
        </article>
    );

    const renderTopCard = (result: TopSearchResult) => {
        const title = result.kind === 'song' ? result.item.title : result.item.name;
        const open = () => {
            if (result.kind === 'song') {
                const idx = matchingSongs.findIndex((s) => s.path === result.item.path);
                playMatchedSong(idx >= 0 ? idx : 0);
            } else if (result.kind === 'artist') {
                openArtist(result.item);
            } else {
                openAlbum(result.item);
            }
        };

        return (
            <article
                key={
                    result.kind === 'song'
                        ? `song:${result.item.path}`
                        : result.kind === 'artist'
                          ? `artist:${result.item.name}`
                          : `album:${result.item.name}:${result.item.artist}`
                }
                data-music-context-target
                className="search-top-card"
            >
                <div className="search-top-artwork">
                    {result.kind === 'artist' ? (
                        <SharedCover className="search-portrait">
                            <CoverImage
                                src={result.item.cover}
                                className="absolute inset-0 size-full"
                            />
                            <button
                                type="button"
                                aria-label={`前往艺人 ${result.item.name}`}
                                onClick={open}
                                className="absolute inset-0 rounded-full"
                            />
                        </SharedCover>
                    ) : result.kind === 'album' ? (
                        <SharedCover className="group/cover relative size-full rounded-md overflow-hidden bg-surface-container-high">
                            <CoverImage
                                src={result.item.cover}
                                className="absolute inset-0 size-full"
                            />
                            <button
                                type="button"
                                aria-label={`前往专辑 ${result.item.name}`}
                                onClick={open}
                                className="absolute inset-0"
                            />
                            <div className="opacity-0 group-hover/cover:opacity-100 transition-opacity">
                                <CardPlayButton
                                    variant="cover"
                                    className="bottom-1/2! left-1/2! -translate-x-1/2 translate-y-1/2"
                                    onClick={() => playAlbum(result.item)}
                                />
                            </div>
                        </SharedCover>
                    ) : (
                        <SongCoverOverlay
                            song={result.item}
                            className="size-full rounded-md"
                            onPlay={open}
                        />
                    )}
                </div>
                <div className="min-w-0">
                    <button type="button" className="search-top-title" onClick={open}>
                        {title}
                    </button>
                    <p className="search-top-subtitle">
                        {result.kind === 'artist'
                            ? '艺人'
                            : result.kind === 'album'
                              ? `专辑 · ${result.item.artist}`
                              : `歌曲 · ${result.item.artist}`}
                    </p>
                </div>
                {result.kind === 'song' ? (
                    <SmartMusicContextMenu
                        className="search-top-menu"
                        items={result.item}
                        context="other"
                        hideSelect
                        variant="clean"
                        buttonClassName="w-8 h-8 [&_svg]:size-4 text-on-surface-variant! hover:text-primary! hover:opacity-100!"
                        onPlay={open}
                        tooltipText="更多操作"
                    />
                ) : (
                    <MusicContextMenu
                        className="search-top-menu"
                        type={result.kind}
                        hideSelect
                        variant="clean"
                        buttonClassName="w-8 h-8 [&_svg]:size-4 text-on-surface-variant! hover:text-primary! hover:opacity-100!"
                        onPlay={
                            result.kind === 'artist'
                                ? () => playArtist(result.item)
                                : () => playAlbum(result.item)
                        }
                        onShowArtist={result.kind === 'artist' ? open : undefined}
                        onShowAlbum={result.kind === 'album' ? open : undefined}
                        tooltipText="更多操作"
                    />
                )}
            </article>
        );
    };

    const renderVideoCard = (video: VideoMetadata, index: number) => (
        <article
            key={video.path}
            onClick={() => playVideo(video, index)}
            className="group cursor-pointer flex flex-col gap-2 min-w-0"
        >
            <div
                data-shelf-cover
                className="relative aspect-video w-full overflow-hidden rounded-xl bg-surface-container-high border border-black/5 dark:border-white/5"
            >
                <CoverImage
                    src={video.thumbnail_path}
                    className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                />
                <div className="absolute bottom-2 right-2 rounded bg-black/70 px-1.5 py-0.5 text-[11px] font-medium text-white backdrop-blur-xs">
                    {formatTime(video.duration)}
                </div>
            </div>
            <div className="min-w-0">
                <p className="truncate text-[14px] font-medium text-on-surface group-hover:text-primary transition-colors">
                    {video.title}
                </p>
            </div>
        </article>
    );

    return (
        <PageContainer hideHeader className="text-on-surface">
            <div className="pb-20">
                {/* 搜索前居中，搜索后平滑过渡至顶部整行悬浮毛玻璃栏 */}
                {activeQuery ? (
                    <div className="sticky top-8 z-30 -mx-8 mb-4 px-8 py-2.5 flex items-center justify-center">
                        <div
                            aria-hidden="true"
                            style={{
                                backgroundColor: 'var(--content-glass-background)',
                                backdropFilter: 'saturate(220%) blur(16px)',
                                WebkitBackdropFilter: 'saturate(220%) blur(16px)',
                                maskImage: 'linear-gradient(to bottom, black 72%, transparent 100%)',
                                WebkitMaskImage: 'linear-gradient(to bottom, black 72%, transparent 100%)',
                            }}
                            className="pointer-events-none absolute -top-8 inset-x-0 -bottom-3 -z-10"
                        />
                        <div className="flex w-full justify-center">
                            {renderSearchForm(true)}
                        </div>
                    </div>
                ) : (
                    <div className="flex flex-col items-center justify-center pt-16 pb-10">
                        <h1 className="mb-6 text-2xl font-bold tracking-tight text-on-surface">搜索</h1>
                        {renderSearchForm(false)}
                    </div>
                )}

                {activeQuery && resultsReady && (
                    <motion.div
                        initial={reducedMotion ? false : { opacity: 0, y: 8 }}
                        animate={{ opacity: 1, y: 0 }}
                        transition={reducedMotion ? { duration: 0 } : { duration: 0.18, ease: 'easeOut' }}
                        className="search-detail search-results"
                    >
                        <div className="search-sections">
                            {loading && (
                                <p role="status" className="search-status">
                                    正在搜索…
                                </p>
                            )}
                            {error && (
                                <p role="alert" className="search-status">
                                    {error}
                                </p>
                            )}
                            {!loading && !error && !hasResults && (
                                <p className="search-status">没有找到与 “{activeQuery}” 匹配的结果</p>
                            )}

                            {!loading && !error && hasResults && (
                                <div className="relative">
                                    <div
                                        className="search-sections"
                                        inert={section !== 'all'}
                                        aria-hidden={section !== 'all'}
                                    >
                                        {topResults.length > 0 && (
                                            <section>
                                                {heading('top', topResults.length > 6)}
                                                <div className="search-top-grid">
                                                    {topResults.slice(0, 6).map(renderTopCard)}
                                                </div>
                                            </section>
                                        )}

                                        {matchingArtists.length > 0 && (
                                            <section>
                                                {heading('artists', matchingArtists.length > 10)}
                                                <HorizontalShelf
                                                    label="艺人"
                                                    className="search-artist-shelf"
                                                    alignToCover
                                                >
                                                    {matchingArtists.slice(0, 25).map(renderArtistCard)}
                                                </HorizontalShelf>
                                            </section>
                                        )}

                                        {matchingAlbums.length > 0 && (
                                            <section>
                                                {heading('albums', matchingAlbums.length > 10)}
                                                <HorizontalShelf
                                                    label="专辑"
                                                    className="search-album-shelf"
                                                    alignToCover
                                                >
                                                    {matchingAlbums.slice(0, 20).map(renderAlbumCard)}
                                                </HorizontalShelf>
                                            </section>
                                        )}

                                        {matchingSongs.length > 0 && (
                                            <section>
                                                {heading('songs', matchingSongs.length > 24)}
                                                <HorizontalShelf label="歌曲" className="search-song-shelf">
                                                    {songColumns.map((column, colIndex) => (
                                                        <div className="search-top-column" key={colIndex}>
                                                            {column.map((song, rowIndex) => {
                                                                const index = colIndex * 3 + rowIndex;
                                                                return (
                                                                    <div
                                                                        data-music-context-target
                                                                        className="search-top-song group"
                                                                        key={`${song.path}:${index}`}
                                                                        onClick={() => playMatchedSong(index)}
                                                                    >
                                                                        <SongCoverOverlay
                                                                            song={song}
                                                                            className="search-top-cover rounded-md"
                                                                            onPlay={() => playMatchedSong(index)}
                                                                        />
                                                                        <div className="search-top-song-text">
                                                                            <button
                                                                                type="button"
                                                                                className="search-track-title"
                                                                            >
                                                                                {song.title}
                                                                            </button>
                                                                            <span className="search-top-album">
                                                                                {song.artist}
                                                                            </span>
                                                                        </div>
                                                                        <SmartMusicContextMenu
                                                                            items={song}
                                                                            context="other"
                                                                            hideSelect
                                                                            onPlay={() => playMatchedSong(index)}
                                                                            variant="clean"
                                                                            buttonClassName="w-8 h-8 [&_svg]:size-4 text-on-surface-variant! hover:text-primary! hover:opacity-100!"
                                                                            tooltipText="更多操作"
                                                                        />
                                                                    </div>
                                                                );
                                                            })}
                                                        </div>
                                                    ))}
                                                </HorizontalShelf>
                                            </section>
                                        )}

                                        {videoResults.length > 0 && (
                                            <section>
                                                {heading('videos', videoResults.length > 8)}
                                                <HorizontalShelf
                                                    label="视频"
                                                    className="search-video-shelf"
                                                    alignToCover
                                                >
                                                    {videoResults.slice(0, 16).map(renderVideoCard)}
                                                </HorizontalShelf>
                                            </section>
                                        )}
                                    </div>

                                    <AnimatePresence initial={false}>
                                        {section !== 'all' && (
                                            <motion.div
                                                key={section}
                                                {...detailMotion}
                                                transition={reducedMotion ? { duration: 0 } : detailMotion.transition}
                                                className="absolute inset-0 z-20 min-h-full bg-surface dark:bg-surface-container-low base-theme:bg-background"
                                            >
                                                <section>
                                                    <h2>{sectionNames[section]}</h2>
                                                    {section === 'top' && (
                                                        <div className="search-top-grid">
                                                            {topResults.slice(0, 24).map(renderTopCard)}
                                                        </div>
                                                    )}
                                                    {section === 'artists' && (
                                                        <div className="search-artist-grid">
                                                            {matchingArtists.map(renderArtistCard)}
                                                        </div>
                                                    )}
                                                    {section === 'albums' && (
                                                        <div className="search-album-grid">
                                                            {matchingAlbums.map(renderAlbumCard)}
                                                        </div>
                                                    )}
                                                    {section === 'songs' && (
                                                        <SongListView
                                                            songs={matchingSongs}
                                                            context="other"
                                                            onPlay={(song, index, options) => {
                                                                void playSong({
                                                                    song,
                                                                    index,
                                                                    options,
                                                                    playlist: matchingSongs,
                                                                    context: {
                                                                        type: 'search',
                                                                        name: `搜索: ${activeQuery}`,
                                                                    },
                                                                });
                                                            }}
                                                        />
                                                    )}
                                                    {section === 'videos' && (
                                                        <div className="search-video-grid">
                                                            {videoResults.map(renderVideoCard)}
                                                        </div>
                                                    )}
                                                </section>
                                            </motion.div>
                                        )}
                                    </AnimatePresence>
                                </div>
                            )}
                        </div>
                    </motion.div>
                )}
            </div>
        </PageContainer>
    );
}
