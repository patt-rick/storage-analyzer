import { useEffect } from "react";
import type { Candidate } from "../api";

interface Props {
  c: Candidate;
  x: number;
  y: number;
  onReveal: (c: Candidate) => void;
  onNever: (c: Candidate) => void;
  /** "Never sweep this" can't be used (a clean is running). */
  neverDisabled?: boolean;
  onClose: () => void;
}

export function ContextMenu({ c, x, y, onReveal, onNever, neverDisabled, onClose }: Props) {
  useEffect(() => {
    const close = () => onClose();
    window.addEventListener("click", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("blur", close);
    };
  }, [onClose]);
  return (
    <div className="context-menu" style={{ left: x, top: y }} role="menu">
      <button role="menuitem" onClick={() => onReveal(c)}>
        Reveal in Explorer
      </button>
      <button role="menuitem" disabled={neverDisabled} onClick={() => onNever(c)}>
        Never sweep this
      </button>
    </div>
  );
}
