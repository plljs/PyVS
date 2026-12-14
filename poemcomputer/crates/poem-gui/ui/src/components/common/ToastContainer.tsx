import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useUIStore, type Toast } from '../../stores/useUIStore';
import { X, CheckCircle, AlertCircle, AlertTriangle, Info } from 'lucide-react';
import './ToastContainer.css';

export function ToastContainer() {
  const toasts = useUIStore((state) => state.toasts);
  const removeToast = useUIStore((state) => state.removeToast);
  if (toasts.length === 0) return null;
  return createPortal(
    <div className="poem-toast-region" aria-label="Notifications">
      {toasts.slice(-4).map(toast => (
        <ToastItem key={toast.id} toast={toast} onClose={() => removeToast(toast.id)} />
      ))}
    </div>, document.body,
  );
}

function ToastItem({ toast, onClose }: { toast: Toast; onClose: () => void }) {
  const [leaving, setLeaving] = useState(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => {
    const timer = setTimeout(() => setLeaving(true), Math.max(0, (toast.duration || 3000) - 280));
    return () => { clearTimeout(timer); clearTimeout(closeTimer.current); };
  }, [toast.id, toast.duration]);
  const icons = { success: CheckCircle, error: AlertCircle, warning: AlertTriangle, info: Info };
  const Icon = icons[toast.type];
  return (
    <div className={`poem-toast poem-toast--${toast.type}${leaving ? ' poem-toast--leaving' : ''}`}
      role={toast.type === 'error' ? 'alert' : 'status'} aria-atomic="true">
      <Icon className="poem-toast-icon" size={21} aria-hidden="true" />
      <span className="poem-toast-message">{toast.message}</span>
      {toast.action && (
        <button className="poem-toast-action" style={{ textDecoration: 'underline', fontWeight: 600, whiteSpace: 'nowrap' }}
          onClick={() => { toast.action?.onClick(); setLeaving(true); closeTimer.current = setTimeout(onClose, 280); }}>
          {toast.action.label}
        </button>
      )}
      <button className="poem-toast-close" aria-label="Dismiss notification" disabled={leaving}
        onClick={() => { setLeaving(true); closeTimer.current = setTimeout(onClose, 280); }}>
        <X size={16} aria-hidden="true" />
      </button>
    </div>
  );
}
