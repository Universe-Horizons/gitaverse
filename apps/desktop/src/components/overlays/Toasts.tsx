import { useAppState, useStore } from '../../state/context';
import { Icon } from '../Icon';

/** Bottom-right notifications. Errors stay until closed and may offer fixes; most actions offer Undo. */
export function Toasts() {
  const s = useAppState();
  const store = useStore();
  return (
    <div className="toasts" aria-live="polite">
      {s.toasts.map((t) => {
        const error = t.kind === 'error';
        return (
          <div
            key={t.id}
            className={error ? 'toast error' : 'toast'}
            role={error ? 'alert' : 'status'}
          >
            <div style={{ display: 'flex', alignItems: 'flex-start', gap: 9 }}>
              <Icon
                name={t.icon ?? (error ? 'error' : 'info')}
                size={17}
                color={error ? 'var(--del)' : 'var(--accent)'}
              />
              <span style={{ flex: 1, fontSize: 12.5, lineHeight: 1.45, textWrap: 'pretty' }}>
                {t.msg}
              </span>
              {t.undo ? (
                <button
                  type="button"
                  className="toast-undo"
                  onClick={(e) => {
                    e.stopPropagation();
                    store.dismissToast(t.id);
                    store.undo();
                  }}
                >
                  Undo
                </button>
              ) : null}
              <button
                type="button"
                className="icon-btn"
                aria-label="Dismiss notification"
                style={{ fontSize: 16 }}
                onClick={(e) => {
                  e.stopPropagation();
                  store.dismissToast(t.id);
                }}
              >
                close
              </button>
            </div>
            {t.fix ? (
              <span className="muted" style={{ fontSize: 12, paddingLeft: 26 }}>
                {t.fix}
              </span>
            ) : null}
            {t.actions?.length ? (
              <div style={{ display: 'flex', gap: 6, paddingLeft: 26 }}>
                {t.actions.map((a) => (
                  <button
                    type="button"
                    key={a.label}
                    className="btn"
                    style={{ height: 26, borderRadius: 6 }}
                    onClick={(e) => {
                      e.stopPropagation();
                      store.dismissToast(t.id);
                      a.run();
                    }}
                  >
                    {a.label}
                  </button>
                ))}
              </div>
            ) : null}
          </div>
        );
      })}
    </div>
  );
}
