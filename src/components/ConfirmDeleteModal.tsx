import { useEffect, useRef, useState } from "react";

interface ConfirmDeleteModalProps {
  count: number;
  onCancel: () => void;
  onConfirm: () => Promise<void> | void;
}

export function ConfirmDeleteModal({
  count,
  onCancel,
  onConfirm,
}: ConfirmDeleteModalProps) {
  const [deleting, setDeleting] = useState(false);
  const cancelBtnRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    cancelBtnRef.current?.focus();
  }, []);

  const handleConfirm = async () => {
    if (deleting) return;
    setDeleting(true);
    try {
      await onConfirm();
    } finally {
      setDeleting(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      onClick={() => {
        if (!deleting) onCancel();
      }}
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="confirm-delete-title"
      aria-describedby="confirm-delete-desc"
    >
      <div className="modal-content modal-sm" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div>
            <strong id="confirm-delete-title" className="text-danger">
              ¿Eliminar {count} {count === 1 ? "imagen" : "imágenes"} permanentemente?
            </strong>
            <div className="modal-sub">Acción destructiva e irreversible</div>
          </div>
          <button
            className="btn btn-xs"
            onClick={onCancel}
            disabled={deleting}
            aria-label="Cerrar"
          >
            ×
          </button>
        </div>

        <div className="modal-form-body">
          <div id="confirm-delete-desc" className="ops-alert ops-alert-err">
            Se {count === 1 ? "eliminará" : "eliminarán"}{" "}
            <strong>
              {count} {count === 1 ? "imagen" : "imágenes"}
            </strong>{" "}
            de forma <strong>permanente del disco</strong>. Esta operación es{" "}
            <strong>irreversible</strong> y no podrá recuperarse desde el historial
            (<em>journal</em>) de Opsis.
          </div>

          <div className="modal-actions-end">
            <button
              ref={cancelBtnRef}
              type="button"
              className="btn"
              onClick={onCancel}
              disabled={deleting}
            >
              Cancelar
            </button>
            <button
              type="button"
              className="btn btn-danger"
              onClick={handleConfirm}
              disabled={deleting}
            >
              {deleting ? "Eliminando…" : "Eliminar permanentemente"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
