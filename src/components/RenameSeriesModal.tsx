import { useEffect, useRef, useState } from "react";

interface RenameSeriesModalProps {
  currentName: string;
  title?: string;
  subtitle?: string;
  label?: string;
  placeholder?: string;
  emptyError?: string;
  onCancel: () => void;
  onConfirm: (newName: string) => Promise<void> | void;
}

export function RenameSeriesModal({
  currentName,
  title = "Renombrar serie",
  subtitle = "Solo cambia el nombre visible en Opsis; no modifica carpetas en disco.",
  label = "Nuevo nombre",
  placeholder = "Nombre de la serie",
  emptyError = "El nombre de la serie no puede estar vacío.",
  onCancel,
  onConfirm,
}: RenameSeriesModalProps) {
  const [name, setName] = useState(currentName);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  const trimmed = name.trim();
  const canSave = trimmed.length > 0 && !saving;

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!trimmed) {
      setError(emptyError);
      return;
    }
    if (trimmed === currentName.trim()) {
      onCancel();
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onConfirm(trimmed);
    } catch (err) {
      setError(String(err));
      setSaving(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      onClick={onCancel}
      role="dialog"
      aria-modal="true"
      aria-labelledby="rename-series-title"
    >
      <div className="modal-content modal-sm" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div>
            <strong id="rename-series-title">{title}</strong>
            <div className="modal-sub">{subtitle}</div>
          </div>
          <button className="btn btn-xs" onClick={onCancel} aria-label="Cerrar">
            ×
          </button>
        </div>

        <form className="modal-form-body" onSubmit={handleSubmit}>
          <label className="ops-field">
            <span>{label}</span>
            <input
              ref={inputRef}
              type="text"
              className="ops-input"
              value={name}
              onChange={(e) => {
                setName(e.target.value);
                if (error) setError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  e.stopPropagation();
                  onCancel();
                }
              }}
              placeholder={placeholder}
              maxLength={200}
            />
          </label>

          {error && <div className="ops-alert ops-alert-err">{error}</div>}

          <div className="modal-actions-end">
            <button
              type="button"
              className="btn"
              onClick={onCancel}
              disabled={saving}
            >
              Cancelar
            </button>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={!canSave}
            >
              {saving ? "Guardando…" : "Guardar"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
