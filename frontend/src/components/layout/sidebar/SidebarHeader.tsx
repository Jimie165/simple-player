import clsx from 'clsx';
import { motion, useReducedMotion } from 'framer-motion';
import { MdArrowBack, MdMenu } from 'react-icons/md';
import CustomTooltip from '@/components/common/CustomTooltip';
import appLogo from '@/assets/logo.png';

interface SidebarHeaderProps {
  collapsed: boolean;
  onToggle: () => void;
  canGoBack: boolean;
  onBack: () => void;
}

export default function SidebarHeader({ collapsed, onToggle, canGoBack, onBack }: SidebarHeaderProps) {
  const reducedMotion = useReducedMotion();
  const transition = reducedMotion ? { duration: 0 } : { type: 'spring' as const, stiffness: 320, damping: 30 };
  return (
    <>
      {/* 返回按钮与应用图标 */}
      <div className="relative flex items-center h-12 w-full px-3 overflow-visible">
        <motion.div
          initial={false}
          animate={{ opacity: canGoBack ? 1 : 0, x: canGoBack ? 0 : -20, scale: canGoBack ? 1 : 0.85 }}
          transition={transition}
          inert={!canGoBack}
          aria-hidden={!canGoBack}
          className={clsx("absolute left-3 z-20", !canGoBack && "pointer-events-none")}
        >
          <CustomTooltip text="返回上级" placement="bottom">
            <button
              onClick={onBack}
              aria-label="返回上级"
              className="w-10 h-10 flex items-center justify-center rounded-full hover:bg-on-surface/8 transition-colors"
            >
              <MdArrowBack className="text-[22px] text-on-surface-variant" />
            </button>
          </CustomTooltip>
        </motion.div>

        <motion.div
          initial={false}
          animate={{ x: canGoBack ? 40 : 0, opacity: canGoBack && collapsed ? 0 : 1 }}
          transition={transition}
          aria-hidden={canGoBack && collapsed}
          className="flex items-center"
        >
          <div className="w-10 h-10 flex items-center justify-center shrink-0">
            <img
              src={appLogo}
              alt="App Logo"
              className="w-7 h-7 object-contain rounded-full"
            />
          </div>

          <span className={clsx(
            "whitespace-nowrap font-semibold text-[16px] tracking-tight text-on-surface ml-1 transition-all duration-300",
            collapsed ? "opacity-0 w-0 scale-95" : "opacity-100 w-auto scale-100"
          )}>
            Simple Player
          </span>
        </motion.div>
      </div>

      {/* 汉堡菜单 */}
      <div className="px-3 mt-0.5 flex">
        <CustomTooltip
          text={collapsed ? "展开菜单" : "收起菜单"}
          placement="bottom"
        >
          <button
            onClick={onToggle}
            className="group relative flex items-center justify-center w-10 h-10"
          >
            <div className={clsx(
              "absolute inset-0 rounded-full transition-colors duration-200",
              "bg-transparent group-hover:bg-on-surface/8"
            )} />

            <div className="relative z-10 w-10 h-10 flex items-center justify-center shrink-0">
              <MdMenu className="text-[22px] text-on-surface-variant" />
            </div>
          </button>
        </CustomTooltip>
      </div>
    </>
  );
}
