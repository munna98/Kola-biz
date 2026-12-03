/**
 * useSyncRefresh
 *
 * Listens for the `sync:data-changed` Tauri event that the background sync
 * task emits whenever it successfully pulled new rows from Turso into the
 * local SQLite database.  Callers can supply `onRefresh` callbacks that will
 * be invoked so their component re-fetches its data without a full page reload.
 *
 * Usage:
 *   useSyncRefresh({
 *     onProductsChange: () => reloadProducts(),
 *     onVouchersChange: () => reloadVouchers(),
 *   });
 */
import { useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';

interface SyncRefreshOptions {
  /** Called whenever the background sync pulled data (may include product changes). */
  onProductsChange?: () => void;
  /** Called whenever the background sync pulled data (may include voucher changes). */
  onVouchersChange?: () => void;
  /** Called for any pulled data — a catch-all refresh. */
  onAnyChange?: () => void;
  /** When true (e.g. a create/edit modal is open), defer refresh until unpaused. */
  paused?: boolean;
}

export function useSyncRefresh({
  onProductsChange,
  onVouchersChange,
  onAnyChange,
  paused = false,
}: SyncRefreshOptions) {
  const callbacksRef = useRef({ onProductsChange, onVouchersChange, onAnyChange });
  callbacksRef.current = { onProductsChange, onVouchersChange, onAnyChange };

  const pausedRef = useRef(paused);
  pausedRef.current = paused;

  const pendingRef = useRef(false);

  const runCallbacks = () => {
    callbacksRef.current.onAnyChange?.();
    callbacksRef.current.onProductsChange?.();
    callbacksRef.current.onVouchersChange?.();
  };

  useEffect(() => {
    const unlisten = listen<{ company_id: string; pulled: number; pushed: number }>(
      'sync:data-changed',
      () => {
        if (pausedRef.current) {
          pendingRef.current = true;
          return;
        }
        runCallbacks();
      }
    );

    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (!paused && pendingRef.current) {
      pendingRef.current = false;
      runCallbacks();
    }
  }, [paused]);
}
