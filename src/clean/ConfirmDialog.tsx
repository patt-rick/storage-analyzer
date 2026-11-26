import { useId } from "react";
import { createPortal } from "react-dom";
import type { Candidate } from "../api";
import { humanSize } from "../format";
import { ANDROID_KEY, CACHE_KEY, DOCKER_KEY, groupCandidates, noun } from "./grouping";
import { useModal } from "./useModal";

interface Props {
  items: Candidate[];
  dryRun: boolean;
  /** Recycle Bin mode: what Sweep deletes itself goes to the bin. */
  recycle?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * Caches Sweep deletes itself (no tool cleans them): Cargo's and Gradle's.
 * Mirrors the `tool: None` rows of `CACHES` in src-tauri/src/sources/caches.rs.
 */
const deletedByHand = (c: Candidate) => c.id.startsWith("cache:cargo-") || c.id === "cache:gradle";

export function ConfirmDialog({ items, dryRun, recycle = false, onConfirm, onCancel }: Props) {
  const headingId = useId();
  const mainId = useId();
  const toolId = useId();
  const handId = useId();
  const pnpmId = useId();
  const dockerId = useId();
  const androidId = useId();
  const total = items.reduce((s, c) => s + (c.size ?? 0), 0);
  const unmeasured = items.filter((c) => c.size == null).length;
  const kinds = groupCandidates(items, "kind");
  const n = items.length;
  const caches = items.filter((c) => c.kind === "cache").sort((a, b) => (b.size ?? -1) - (a.size ?? -1));
  const hasTool = !dryRun && caches.some((c) => !deletedByHand(c));
  const hasByHand = !dryRun && caches.some(deletedByHand);
  const hasPnpm = !dryRun && caches.some((c) => c.id === "cache:pnpm");
  const docker = items.filter((c) => c.kind === "docker").sort((a, b) => (b.size ?? -1) - (a.size ?? -1));
  const hasDocker = !dryRun && docker.length > 0;
  const android = items.filter((c) => c.kind === "android").sort((a, b) => (b.size ?? -1) - (a.size ?? -1));
  const hasAndroid = !dryRun && android.length > 0;
  // In Recycle Bin mode, what still goes for good: a tool's own clean, Docker.
  const forGood = hasTool || hasDocker;
  const size = humanSize(total);
  const described = [
    mainId,
    hasTool && toolId,
    hasByHand && handId,
    hasPnpm && pnpmId,
    hasDocker && dockerId,
    hasAndroid && androidId,
  ]
    .filter(Boolean)
    .join(" ");

  const modalRef = useModal(onCancel);

  return createPortal(
    <div className="modal-backdrop" ref={modalRef}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={headingId}
        aria-describedby={described}
        tabIndex={-1}
      >
        <h2 id={headingId}>
          {dryRun
            ? `Dry run: check ${size}?`
            : !recycle
              ? `Delete ${size} permanently?`
              : forGood
                ? `Clean ${size}? Some items are deleted permanently`
                : `Move ${size} to the Recycle Bin?`}
          {unmeasured > 0 && ` (${unmeasured} not yet measured)`}
        </h2>
        <p id={mainId}>
          {n} {noun(items)}{" "}
          {dryRun
            ? "will be checked; nothing will be deleted."
            : recycle
              ? `will be moved to the Recycle Bin, where ${n === 1 ? "it" : "they"} can be restored.${
                  items.some((c) => c.kind === "cache" || c.kind === "android")
                    ? " Caches and Android items are renamed first (…sweep-deleting-…): after a restore, rename them back."
                    : ""
                }`
              : `will be permanently deleted. ${n === 1 ? "It" : "They"} can be rebuilt, but not restored.`}
        </p>
        {hasTool && (
          <p id={toolId}>
            Caches are cleaned with their own tool (npm, pnpm, yarn, pip, dotnet). If the tool isn't installed, the
            folder is {recycle ? "moved to the Recycle Bin" : "deleted"} instead (never the pnpm store).
            {recycle && " A tool's clean can't go to the Recycle Bin: it is for good."}
          </p>
        )}
        {hasByHand && (
          <p id={handId}>
            {recycle ? "Cargo and Gradle caches go to the Recycle Bin." : "Cargo and Gradle caches are deleted."}
          </p>
        )}
        {hasPnpm && (
          <p id={pnpmId}>
            pnpm's store is only pruned: it frees what no project uses, which may be much less than its size.
          </p>
        )}
        {hasDocker && (
          <p id={dockerId}>
            Docker items are removed with docker itself, one at a time: stopped containers first, then exactly the
            images listed here, then the build cache. A removed container can't be restored; its volumes stay. Docker
            Desktop's disk file shrinks only after it is compacted.
            {recycle && " Docker items can't go to the Recycle Bin."}
          </p>
        )}
        {hasAndroid && (
          <p id={androidId}>
            {recycle
              ? "Emulators (with their settings), system images and build-tools go to the Recycle Bin."
              : "Emulators are deleted with their settings; system images and build-tools are deleted."}{" "}
            Android Studio's SDK Manager can install them again.
          </p>
        )}
        <ul className="confirm-kinds">
          {kinds.map((g) => (
            <li key={g.key}>
              <span className="dot" style={{ background: `var(--kind-${g.candidates[0].kind})` }} />
              <span>{`${g.label}: ${g.candidates.length} · ${humanSize(g.total)}`}</span>
              {g.key === CACHE_KEY && (
                <ul>
                  {caches.map((c) => (
                    <li key={c.id}>{`${c.folder} · ${c.size == null ? "not yet measured" : humanSize(c.size)}`}</li>
                  ))}
                </ul>
              )}
              {g.key === ANDROID_KEY && (
                <ul>
                  {android.map((c) => (
                    <li key={c.id}>{`${c.folder} · ${c.size == null ? "not yet measured" : humanSize(c.size)}`}</li>
                  ))}
                </ul>
              )}
              {g.key === DOCKER_KEY && (
                <ul>
                  {docker.map((c) => {
                    // Images are listed by what they are removed as: tags, or a
                    // dangling image's short id. A container is the row itself.
                    const images = c.id.startsWith("docker:container:") ? [] : (c.docker?.items ?? []);
                    return (
                      <li key={c.id}>
                        {`${c.folder} · ${c.size == null ? "not yet measured" : humanSize(c.size)}`}
                        {images.length > 0 && (
                          <ul>
                            {images.map((i) => (
                              <li key={i.id}>{i.labels.join(", ")}</li>
                            ))}
                          </ul>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </li>
          ))}
        </ul>
        <div className="modal-actions">
          {/* Focus starts on Cancel, never on the destructive button. */}
          <button autoFocus onClick={onCancel}>
            Cancel
          </button>
          <button
            className={dryRun || (recycle && !forGood) ? "primary" : "danger"}
            disabled={n === 0}
            onClick={onConfirm}
          >
            {dryRun ? "Run dry run" : recycle ? "Move to Recycle Bin" : "Delete permanently"}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
