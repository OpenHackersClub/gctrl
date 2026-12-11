import { useEffect } from "react"
import { api } from "../api/client"
import { type TaskCapture, isImage } from "../lib/agent-graph"

/**
 * Full-size view of a run's captures. The image loads from the kernel's
 * capture route through the dev proxy; a GIF plays in the `img` element.
 * Spec: agent-panel.md § Captures.
 */
export function CaptureViewer({
  runId,
  captures,
  index,
  onIndex,
  onClose,
}: {
  runId: string
  captures: readonly TaskCapture[]
  index: number
  onIndex: (index: number) => void
  onClose: () => void
}) {
  const capture = captures[index]
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose()
      else if (e.key === "ArrowLeft" && index > 0) onIndex(index - 1)
      else if (e.key === "ArrowRight" && index < captures.length - 1) onIndex(index + 1)
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [index, captures.length, onIndex, onClose])
  if (!capture) return null
  const url = api.agents.captureUrl(runId, capture.id)
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={capture.label}
      data-testid="capture-viewer"
      className="fixed inset-0 z-50 flex flex-col items-center justify-center bg-black/85 p-6"
    >
      <button
        type="button"
        aria-label="Close viewer"
        onClick={onClose}
        className="absolute inset-0 cursor-default"
      />
      <div className="relative flex flex-col items-center gap-2 max-w-full max-h-full">
        {isImage(capture.media_type) ? (
          <img
            src={url}
            alt={capture.caption ?? capture.label}
            data-testid="capture-viewer-image"
            className="max-w-[90vw] max-h-[75vh] object-contain border border-zinc-800"
          />
        ) : (
          <a href={url} className="text-emerald-300 underline text-sm font-mono">
            Open {capture.label} ({capture.media_type})
          </a>
        )}
        <p className="text-[12px] font-mono text-zinc-300">{capture.caption ?? capture.label}</p>
        <p className="text-[10px] font-mono text-zinc-500">
          {capture.source}
          {capture.at ? ` · ${capture.at}` : ""} · {index + 1} / {captures.length}
        </p>
        <div className="flex gap-2 text-[11px] font-mono">
          <button
            type="button"
            disabled={index === 0}
            onClick={() => onIndex(index - 1)}
            className="px-2 py-1 border border-zinc-700 text-zinc-300 disabled:opacity-30 cursor-pointer"
          >
            Prev
          </button>
          <button
            type="button"
            disabled={index >= captures.length - 1}
            onClick={() => onIndex(index + 1)}
            className="px-2 py-1 border border-zinc-700 text-zinc-300 disabled:opacity-30 cursor-pointer"
          >
            Next
          </button>
          <button
            type="button"
            data-testid="capture-viewer-close"
            onClick={onClose}
            className="px-2 py-1 border border-zinc-700 text-zinc-300 cursor-pointer"
          >
            Close
          </button>
        </div>
      </div>
    </div>
  )
}
