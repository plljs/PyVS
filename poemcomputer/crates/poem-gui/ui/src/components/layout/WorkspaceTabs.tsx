import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { usePanelStore } from '../../stores/usePanelStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Plus, X, SquareSplitHorizontal, PanelLeftClose, ListX, CircleX } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useUIStore } from '../../stores/useUIStore';
import './WorkspaceTabs.css';

interface WorkspaceTabsProps {
  onNewPanel?: () => void;
}

interface TabMenuState {
  x: number;
  y: number;
  panelId: string;
}

// 长按/拖拽阈值：移动超过该像素才开始排序拖拽（区分点击 vs 拖拽）
const DRAG_ACTIVATE_PX = 6;
// 向下拖离标签栏多少像素视为"拖出窗口"
const DETACH_DOWN_PX = 70;
const RETURN_DOWN_PX = 130;

export function WorkspaceTabs({ onNewPanel }: WorkspaceTabsProps) {
  useLocaleRefresh();
  const panels = usePanelStore((s) => s.panels);
  const activePanelId = usePanelStore((s) => s.activePanelId);
  const splitPanelId = usePanelStore((s) => s.splitPanelId);
  const isDetached = usePanelStore((s) => s.isDetachedWindow);
  const { sessions } = useSessionStore();
  const tabBarRef = useRef<HTMLDivElement>(null);
  const addToast = useUIStore((s) => s.addToast);

  const visiblePanels = panels.filter((p) => !p.detached);

  // Drag state (pointer-based).
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const dragRef = useRef<{
    panelId: string;
    startX: number;
    startY: number;
    lastX: number;
    lastY: number;
    engaged: boolean; // became a real drag (past threshold)
    willDetach: boolean; // currently hovering the detach zone
    lastIndex: number; // 上次应用的可见插入索引（去抖冗余 reorder）
  } | null>(null);

  // Right-click context menu.
  const [menu, setMenu] = useState<TabMenuState | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const handleNewPanel = useCallback(async () => {
    if (onNewPanel) { onNewPanel(); return; }
    await usePanelStore.getState().createSessionAndBindPanel();
  }, [onNewPanel]);

  const handleRemovePanel = useCallback((e: React.MouseEvent, panelId: string) => {
    e.stopPropagation();
    if (visiblePanels.length <= 1) return;
    usePanelStore.getState().removePanel(panelId);
  }, [visiblePanels.length]);

  const handleActivate = useCallback((panelId: string) => {
    if (panelId === activePanelId) return;
    usePanelStore.getState().activatePanel(panelId);
  }, [activePanelId, panels]);

  const handleSplitToggle = useCallback((e: React.MouseEvent, panelId: string) => {
    e.stopPropagation();
    const store = usePanelStore.getState();
    store.setSplitPanel(store.splitPanelId === panelId ? null : panelId);
  }, []);

  const closeCurrent = useCallback(() => {
    if (!menu) return;
    if (visiblePanels.length <= 1) return;
    usePanelStore.getState().removePanel(menu.panelId);
    setMenu(null);
  }, [menu, visiblePanels.length]);

  const closeOthers = useCallback(() => {
    if (!menu) return;
    usePanelStore.getState().closeOtherPanels(menu.panelId);
    setMenu(null);
  }, [menu]);

  const closeAll = useCallback(() => {
    usePanelStore.getState().closeAllPanels();
    setMenu(null);
  }, []);

  // 计算指针在可见标签序列中的目标插入索引
  const indexFromPointer = useCallback((clientX: number, excludeId: string): number => {
    const bar = tabBarRef.current;
    if (!bar) return 0;
    const items = Array.from(bar.querySelectorAll<HTMLElement>('[data-panel-id]'));
    let index = 0;
    for (const el of items) {
      const id = el.dataset.panelId!;
      if (id === excludeId) continue;
      const r = el.getBoundingClientRect();
      if (clientX > r.left + r.width / 2) index += 1;
    }
    return index;
  }, []);

  // --- Pointer drag handlers ---
  const onTabPointerDown = useCallback((e: React.PointerEvent, panelId: string) => {
    if (e.button !== 0) return; // 仅左键拖拽，右键交给 contextmenu
    // 从关闭/分屏按钮发起的指针事件不进入拖拽/激活逻辑，交由按钮自身 onClick 处理
    if ((e.target as HTMLElement).closest('button')) return;
    if (!isDetached && visiblePanels.length <= 1) return; // 单标签主窗口无需排序
    dragRef.current = {
      panelId,
      startX: e.clientX,
      startY: e.clientY,
      lastX: e.clientX,
      lastY: e.clientY,
      engaged: false,
      willDetach: false,
      lastIndex: visiblePanels.findIndex((p) => p.id === panelId),
    };
    // 捕获指针，确保即使移出标签也能收到 move/up
    (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
  }, [visiblePanels.length, isDetached]);

  const onTabPointerMove = useCallback((e: React.PointerEvent) => {
    const drag = dragRef.current;
    if (!drag) return;
    drag.lastX = e.clientX;
    drag.lastY = e.clientY;

    if (!drag.engaged) {
      const moved = Math.hypot(e.clientX - drag.startX, e.clientY - drag.startY);
      if (moved < DRAG_ACTIVATE_PX) return;
      drag.engaged = true;
      setDraggingId(drag.panelId);
    }

    // 排序（仅主窗口多标签时；分离窗口只有一个标签）
    if (!isDetached && visiblePanels.length > 1) {
      const idx = indexFromPointer(e.clientX, drag.panelId);
      if (idx !== drag.lastIndex) {
        drag.lastIndex = idx;
        usePanelStore.getState().movePanelToIndex(drag.panelId, idx);
      }
    }

    // 拖出/移回检测
    const bar = tabBarRef.current;
    if (bar) {
      const rect = bar.getBoundingClientRect();
      const outside = e.clientX < 0 || e.clientY < 0 || e.clientX > window.innerWidth || e.clientY > window.innerHeight;
      const belowThreshold = isDetached ? RETURN_DOWN_PX : DETACH_DOWN_PX;
      const below = e.clientY > rect.bottom + belowThreshold;
      drag.willDetach = outside || below;
    }
  }, [indexFromPointer, isDetached, visiblePanels.length]);

  const onTabPointerUp = useCallback(async (e: React.PointerEvent) => {
    const drag = dragRef.current;
    dragRef.current = null;
    (e.currentTarget as HTMLElement).releasePointerCapture?.(e.pointerId);
    if (!drag) return;

    // 未真正拖拽 = 视为点击
    if (!drag.engaged) {
      handleActivate(drag.panelId);
      return;
    }

    setDraggingId(null);
    const panelId = drag.panelId;
    const panel = panels.find(p => p.id === panelId);
    const sessionId = panel?.sessionId;

    if (!drag.willDetach || !sessionId) return; // 仅是排序，未拖出

    if (isDetached) {
      try {
        await invoke('reattach_session_to_main', { sessionId, panelId });
        addToast({ type: 'info', message: translateCurrent("ui.text.2172d23cef1a") });
        await getCurrentWindow().close().catch(() => window.close());
      } catch (err) {
        console.error('[tabs] reattach failed', err);
        addToast({ type: 'error', message: translateCurrent("ui.text.f5e4ce48dc67", { p0: formatInvokeError(err) }) });
      }
      return;
    }

    try {
      await invoke('create_panel_window', { sessionId, panelId: `${sessionId}-${Date.now().toString(36)}` });
      await usePanelStore.getState().dropPanel(panelId);
      addToast({ type: 'info', message: translateCurrent("ui.text.274ab9c578c4") });
    } catch (err) {
      console.error('[tabs] drag-out failed', err);
      addToast({ type: 'error', message: translateCurrent("ui.text.a7ed97092958", { p0: formatInvokeError(err) }) });
    }
  }, [handleActivate, panels, isDetached, addToast]);

  // 全局指针抬起兜底：指针捕获丢失时也能复位拖拽状态
  useEffect(() => {
    if (!draggingId) return;
    const cancel = () => { dragRef.current = null; setDraggingId(null); };
    window.addEventListener('pointercancel', cancel);
    return () => window.removeEventListener('pointercancel', cancel);
  }, [draggingId]);

  // 右键菜单：点击外部 / ESC 关闭
  useEffect(() => {
    if (!menu) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) setMenu(null);
    };
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') setMenu(null); };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [menu]);

  const openMenu = useCallback((e: React.MouseEvent, panelId: string) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, panelId });
  }, []);

  if (visiblePanels.length === 0) return null;

  const targetIsActive = menu ? menu.panelId === activePanelId : false;
  const showCloseCurrent = visiblePanels.length > 1;

  return (
    <div
      ref={tabBarRef}
      className="tab-bar workspace-pane-header flex items-center overflow-x-auto px-1.5"
      style={{
        backgroundColor: 'color-mix(in srgb, var(--glass-bg) 70%, transparent)',
        backdropFilter: 'var(--glass-blur)',
        WebkitBackdropFilter: 'blur(18px) saturate(140%)',
      }}
    >
      {visiblePanels.map((panel, idx) => {
        const isActive = panel.id === activePanelId;
        const isSplit = panel.id === splitPanelId;
        const session = sessions.find(s => s.id === panel.sessionId);
        const hasStream = panel.messages.some(m => m.status === 'streaming' || m.status === 'pending');
        const isDragging = draggingId === panel.id;

        return (
          <div
            key={panel.id}
            data-panel-id={panel.id}
            onPointerDown={(e) => onTabPointerDown(e, panel.id)}
            onPointerMove={onTabPointerMove}
            onPointerUp={onTabPointerUp}
            onContextMenu={(e) => openMenu(e, panel.id)}
            className={`tab-item group relative flex items-center gap-1.5 px-3 py-1.5 cursor-pointer select-none whitespace-nowrap text-sm${isDragging ? ' is-dragging' : ''}${isActive ? ' tab-item-active' : ''}`}
            style={{ color: isActive ? 'var(--color-text-primary)' : 'var(--color-text-secondary)' }}
            title={isDetached ? translateCurrent("ui.text.10a7a06c4922") : translateCurrent("ui.text.4b9237a42086")}
          >
            <span className="tab-title truncate max-w-[140px] font-medium">
              {session?.title || translateCurrent("ui.text.17098eeeeb39", { p0: idx + 1 })}
            </span>
            {hasStream && (
              <span className="inline-block h-1.5 w-1.5 shrink-0 animate-pulse rounded-full" style={{ backgroundColor: 'var(--color-accent)' }} />
            )}
            {!isDetached && visiblePanels.length > 1 && (
              <>
                <button
                  onClick={(e) => handleRemovePanel(e, panel.id)}
                  className="tab-action opacity-0 group-hover:opacity-100 rounded p-0.5 hover:bg-black/10 dark:hover:bg-white/10 transition-opacity"
                  title={translateCurrent("ui.text.e453bb7ac8e1")}
                >
                  <X className="h-3 w-3" />
                </button>
                <button
                  onClick={(e) => handleSplitToggle(e, panel.id)}
                  className={`tab-action rounded p-0.5 transition-opacity${isSplit ? ' split-active' : ' opacity-0 group-hover:opacity-100 hover:bg-black/10 dark:hover:bg-white/10'}`}
                  title={isSplit ? translateCurrent("ui.text.8e20ea7fe524") : translateCurrent("ui.text.9d9b36511652")}
                >
                  <SquareSplitHorizontal className="h-3 w-3" />
                </button>
              </>
            )}
          </div>
        );
      })}
      {!isDetached && (
        <button
          onClick={handleNewPanel}
          className="flex items-center gap-1 px-2 py-1.5 text-sm rounded transition-colors hover:bg-black/5 dark:hover:bg-white/5"
          style={{ color: 'var(--color-text-secondary)' }}
          title={translateCurrent("ui.text.213875c5cdb8")}
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
      )}

      {menu && (
        <div
          ref={menuRef}
          className="tab-context-menu fixed z-50 min-w-[168px] rounded-md border py-1 shadow-lg"
          style={{
            left: menu.x,
            top: menu.y,
            borderColor: 'var(--color-border)',
            backgroundColor: 'var(--color-bg-main)',
            color: 'var(--color-text-primary)',
          }}
        >
          <button className="tab-menu-item" onClick={closeCurrent} disabled={!showCloseCurrent}>
            <PanelLeftClose className="h-3.5 w-3.5" />
            <span>{translateCurrent("ui.text.cc8a4e1de7fb")}</span>
          </button>
          <button className="tab-menu-item" onClick={closeOthers} disabled={visiblePanels.length <= 1}>
            <ListX className="h-3.5 w-3.5" />
            <span>{translateCurrent("ui.text.701003bf7912")}</span>
          </button>
          <button className="tab-menu-item" onClick={closeAll}>
            <CircleX className="h-3.5 w-3.5" />
            <span>{translateCurrent("ui.text.4f8e6474a7c3")}</span>
          </button>
          {targetIsActive && <div className="tab-menu-hint">{translateCurrent("ui.text.0297a5b5a1cf")}</div>}
        </div>
      )}
    </div>
  );
}
