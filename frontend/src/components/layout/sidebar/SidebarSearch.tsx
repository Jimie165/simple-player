import { useRef } from 'react';
import clsx from 'clsx';
import { MdSearch } from 'react-icons/md';
import CustomTooltip from '@/components/common/CustomTooltip';

interface SidebarSearchProps {
    collapsed: boolean;
    onToggle: () => void;
    onSearch: (query: string) => void;
}

export default function SidebarSearch({ collapsed, onToggle, onSearch }: SidebarSearchProps) {
    const searchInputRef = useRef<HTMLInputElement>(null);

    const submitSearch = (query: string) => {
        const trimmedQuery = query.trim();
        if (!trimmedQuery) return;
        onSearch(trimmedQuery);
    };

    const handleSearchClick = () => {
        if (collapsed) {
            onToggle();
            setTimeout(() => {
                const input = searchInputRef.current;
                if (!input) return;
                try {
                    input.focus({ preventScroll: true });
                } catch {
                    input.focus();
                }
            }, 300);
            return;
        }

        submitSearch(searchInputRef.current?.value ?? '');
    };

    const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
        if (e.key === 'Enter') {
            submitSearch(e.currentTarget.value);
        }
    };

    return (
        <div className="px-3 mt-1">
            <CustomTooltip
                text="搜索"
                // 只有折叠时显示 Tooltip (以免遮挡输入框)
                disabled={!collapsed}
                placement="bottom"
                className={clsx(collapsed ? "w-10" : "w-full")}
            >
                <div
                    onClick={collapsed ? handleSearchClick : undefined}
                    className={clsx(
                        "group/search relative flex items-center w-full h-10",
                        collapsed && "cursor-pointer"
                    )}
                >
                    {/* 背景层 */}
                    <div className={clsx(
                        "absolute inset-y-0 left-0 rounded-full transition-all duration-300 ease-[cubic-bezier(0.2,0,0,1)]",
                        collapsed
                            ? "w-10 bg-transparent group-hover/tooltip:bg-on-surface/8"
                            : "w-full bg-on-surface/6 group-hover/search:bg-on-surface/9 group-focus-within/search:bg-on-surface/10"
                    )} />

                    {/* 内容容器 */}
                    <div className="relative z-10 flex items-center w-full">
                        <button
                            type="button"
                            aria-label={collapsed ? "展开搜索" : "搜索"}
                            onClick={(event) => {
                                event.stopPropagation();
                                handleSearchClick();
                            }}
                            className={clsx(
                                "flex items-center justify-center shrink-0 w-10 h-10 rounded-full focus:outline-none focus-visible:ring-2 focus-visible:ring-primary/60",
                                !collapsed && "cursor-pointer"
                            )}
                        >
                            <MdSearch className="text-[21px] text-on-surface-variant transition-colors" />
                        </button>

                        {/* 输入框 */}
                        <input
                            ref={searchInputRef}
                            type="text"
                            placeholder="搜索"
                            readOnly={collapsed}
                            onKeyDown={handleKeyDown}
                            className={clsx(
                                "bg-transparent text-[14.5px] text-on-surface placeholder:text-on-surface-variant/65 focus:outline-none min-w-0 transition-all duration-300",
                                collapsed ? "w-0 opacity-0 pointer-events-none" : "w-full opacity-100 ml-1 mr-3"
                            )}
                        />
                    </div>
                </div>
            </CustomTooltip>
        </div>
    );
}
