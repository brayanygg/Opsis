import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  BatchExecutionResultDto,
  BatchSummaryDto,
  FileOpPlanDto,
  FileOpPlanRequest,
} from "../types";

interface FileOpsModalProps {
  volumeId: number;
  volumeName: string;
  imageCount: number;
  recentBatches: BatchSummaryDto[];
  onClose: () => void;
  onCompleted: () => Promise<void>;
  onRevertBatch: (batchId: string) => Promise<void>;
}

export function FileOpsModal({
  volumeId,
  volumeName,
  imageCount,
  recentBatches,
  onClose,
  onCompleted,
  onRevertBatch,
}: FileOpsModalProps) {
  const [mode, setMode] = useState<"rename" | "move">("rename");
  const [prefix, setPrefix] = useState("");
  const [startIndex, setStartIndex] = useState(1);
  const [zeroPad, setZeroPad] = useState(Math.max(2, String(imageCount).length));
  const [targetFolder, setTargetFolder] = useState("");
  const [renameOnMove, setRenameOnMove] = useState(false);

  const [plan, setPlan] = useState<FileOpPlanDto | null>(null);
  const [result, setResult] = useState<BatchExecutionResultDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const buildRequest = (): FileOpPlanRequest => ({
    volumeId,
    mode,
    targetFolder: mode === "move" ? targetFolder : null,
    prefix: mode === "rename" || renameOnMove ? prefix : undefined,
    startIndex: mode === "rename" || renameOnMove ? startIndex : undefined,
    zeroPad: mode === "rename" || renameOnMove ? zeroPad : undefined,
    renameOnMove: mode === "move" ? renameOnMove : undefined,
  });

  const handlePickTargetFolder = async () => {
    try {
      const picked = await open({
        directory: true,
        multiple: false,
        title: "Seleccionar carpeta de destino",
      });
      if (picked && typeof picked === "string") {
        setTargetFolder(picked);
        setPlan(null);
      }
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handlePreview = async () => {
    setErrorMsg(null);
    setResult(null);
    setBusy(true);
    try {
      const dto = await invoke<FileOpPlanDto>("plan_file_ops", {
        request: buildRequest(),
      });
      setPlan(dto);
    } catch (e) {
      setErrorMsg(String(e));
      setPlan(null);
    } finally {
      setBusy(false);
    }
  };

  const handleExecute = async () => {
    if (!plan || plan.hasBlockingErrors || plan.activeOps === 0) return;
    setErrorMsg(null);
    setBusy(true);
    try {
      const exec = await invoke<BatchExecutionResultDto>("execute_file_ops", {
        request: buildRequest(),
      });
      setResult(exec);
      setPlan(null);
      await onCompleted();
    } catch (e) {
      setErrorMsg(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-content ops-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <div>
            <strong>Operaciones en disco — {volumeName}</strong>
            <div className="modal-sub">
              Siempre precedidas por previsualización (<em>dry-run</em>) y journal reversible en SQLite.
            </div>
          </div>
          <button className="btn btn-xs" onClick={onClose}>
            Cerrar
          </button>
        </div>

        <div className="ops-body">
          <div className="view-switcher">
            <button
              className={`switch-btn ${mode === "rename" ? "active" : ""}`}
              onClick={() => {
                setMode("rename");
                setPlan(null);
                setResult(null);
              }}
            >
              Renombrar en lote
            </button>
            <button
              className={`switch-btn ${mode === "move" ? "active" : ""}`}
              onClick={() => {
                setMode("move");
                setPlan(null);
                setResult(null);
              }}
            >
              Mover a carpeta
            </button>
          </div>

          <div className="ops-form">
            {mode === "move" && (
              <>
                <div className="ops-row">
                  <label>Carpeta destino</label>
                  <div className="ops-inline">
                    <input
                      type="text"
                      className="ops-input"
                      value={targetFolder}
                      onChange={(e) => {
                        setTargetFolder(e.target.value);
                        setPlan(null);
                      }}
                      placeholder="Selecciona una carpeta..."
                    />
                    <button className="btn btn-xs" onClick={handlePickTargetFolder}>
                      Examinar…
                    </button>
                  </div>
                </div>
                <label className="checkbox-label">
                  <input
                    type="checkbox"
                    checked={renameOnMove}
                    onChange={(e) => {
                      setRenameOnMove(e.target.checked);
                      setPlan(null);
                    }}
                  />
                  Renombrar secuencialmente según orden actual al mover
                </label>
              </>
            )}

            {(mode === "rename" || renameOnMove) && (
              <div className="ops-grid-3">
                <div className="ops-field">
                  <label>Prefijo (opcional)</label>
                  <input
                    type="text"
                    className="ops-input"
                    value={prefix}
                    onChange={(e) => {
                      setPrefix(e.target.value);
                      setPlan(null);
                    }}
                    placeholder="ej. playa_"
                  />
                </div>
                <div className="ops-field">
                  <label>Número inicial</label>
                  <input
                    type="number"
                    className="ops-input"
                    min={0}
                    value={startIndex}
                    onChange={(e) => {
                      setStartIndex(Math.max(0, Number(e.target.value) || 0));
                      setPlan(null);
                    }}
                  />
                </div>
                <div className="ops-field">
                  <label>Dígitos (padding)</label>
                  <input
                    type="number"
                    className="ops-input"
                    min={1}
                    max={8}
                    value={zeroPad}
                    onChange={(e) => {
                      setZeroPad(Math.max(1, Math.min(8, Number(e.target.value) || 1)));
                      setPlan(null);
                    }}
                  />
                </div>
              </div>
            )}

            <div className="ops-actions-bar">
              <button
                className="btn btn-primary"
                onClick={handlePreview}
                disabled={busy}
              >
                Generar previsualización (Dry-Run)
              </button>
              {plan && (
                <button
                  className="btn btn-danger"
                  onClick={handleExecute}
                  disabled={busy || plan.hasBlockingErrors || plan.activeOps === 0}
                >
                  Confirmar y aplicar ({plan.activeOps} cambios)
                </button>
              )}
            </div>
          </div>

          {errorMsg && <div className="ops-alert ops-alert-err">{errorMsg}</div>}

          {result && (
            <div
              className={`ops-alert ${
                result.failed === 0 ? "ops-alert-ok" : "ops-alert-err"
              }`}
            >
              <strong>
                Lote {result.status === "completed" ? "completado" : "con errores"}:
              </strong>{" "}
              {result.applied} aplicadas · {result.failed} fallidas
              {result.errors.length > 0 && (
                <ul>
                  {result.errors.map((err, i) => (
                    <li key={i}>{err}</li>
                  ))}
                </ul>
              )}
            </div>
          )}

          {plan && (
            <div className="ops-preview">
              <div className="ops-summary">
                <span>Total: {plan.totalOps}</span>
                <span>Cambios: {plan.activeOps}</span>
                <span>Sin cambio: {plan.noOpCount}</span>
                <span>Ciclos (2 fases): {plan.cycleCount}</span>
                <span>EXDEV: {plan.crossDeviceCount}</span>
                {plan.hasBlockingErrors && (
                  <span className="text-danger">⚠ Hay errores bloqueantes</span>
                )}
              </div>

              {plan.globalWarnings.length > 0 && (
                <div className="ops-alert ops-alert-warn">
                  <ul>
                    {plan.globalWarnings.map((w, i) => (
                      <li key={i}>{w}</li>
                    ))}
                  </ul>
                </div>
              )}

              <div className="ops-table-wrap">
                <table className="ops-table">
                  <thead>
                    <tr>
                      <th>#</th>
                      <th>Antes</th>
                      <th></th>
                      <th>Después</th>
                      <th>Estado / Avisos</th>
                    </tr>
                  </thead>
                  <tbody>
                    {plan.ops.map((op) => (
                      <tr
                        key={op.imageId}
                        className={
                          op.blockingErrors.length > 0
                            ? "row-error"
                            : op.isNoOp
                              ? "row-noop"
                              : ""
                        }
                      >
                        <td>{op.opOrder + 1}</td>
                        <td title={op.sourcePath}>{op.sourceName}</td>
                        <td>→</td>
                        <td title={op.targetPath}>{op.targetName}</td>
                        <td>
                          {op.isNoOp && <span className="ops-tag">Sin cambio</span>}
                          {op.isCycleMember && (
                            <span className="ops-tag tag-warn">Ciclo 2 fases</span>
                          )}
                          {op.isCrossDevice && (
                            <span className="ops-tag tag-warn">EXDEV</span>
                          )}
                          {op.blockingErrors.map((e, i) => (
                            <div key={`e-${i}`} className="text-danger">
                              {e}
                            </div>
                          ))}
                          {op.warnings.map((w, i) => (
                            <div key={`w-${i}`} className="text-warn">
                              {w}
                            </div>
                          ))}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {recentBatches.length > 0 && (
            <div className="ops-history">
              <h4>Historial reciente de lotes</h4>
              <ul className="ops-batch-list">
                {recentBatches.map((b) => (
                  <li key={b.batchId}>
                    <span>
                      <strong>{b.opType}</strong> · {b.status} · {b.appliedOps}/
                      {b.totalOps} aplicadas
                      {b.revertedOps > 0 ? ` · ${b.revertedOps} revertidas` : ""}
                      {b.failedOps > 0 ? ` · ${b.failedOps} fallidas` : ""}
                    </span>
                    {(b.status === "completed" ||
                      b.status === "partial_failed" ||
                      b.status === "in_progress") &&
                      b.appliedOps > 0 && (
                        <button
                          className="btn btn-xs"
                          disabled={busy}
                          onClick={async () => {
                            setBusy(true);
                            try {
                              await onRevertBatch(b.batchId);
                            } finally {
                              setBusy(false);
                            }
                          }}
                        >
                          Revertir lote
                        </button>
                      )}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
