import { useEffect, useRef, useState } from "react";

const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

const EXEMPT = "[data-modal-exempt]";

/**
 * Makes a modal truly modal. Render the backdrop into `document.body` (a portal)
 * and give it the returned ref: everything else in the body becomes `inert`, Tab
 * and Shift+Tab cycle inside the modal, and focus returns to where it was on close.
 */
export function useModal(onEscape?: () => void) {
  const [node, setNode] = useState<HTMLElement | null>(null);
  const returnTo = useRef(document.activeElement);
  const escape = useRef(onEscape);
  useEffect(() => {
    escape.current = onEscape;
  });

  useEffect(() => {
    if (!node) return;
    const made: Element[] = [];
    // Everything but the modal and `[data-modal-exempt]` (the window titlebar) goes inert.
    const exempt = (el: Element) => el === node || el.matches(EXEMPT);
    const walk = (parent: Element) => {
      for (const el of Array.from(parent.children)) {
        if (exempt(el) || el.hasAttribute("inert")) continue;
        if (el.contains(node) || el.querySelector(EXEMPT)) walk(el);
        else {
          el.setAttribute("inert", "");
          made.push(el);
        }
      }
    };
    walk(document.body);
    const focusables = () => Array.from(node.querySelectorAll<HTMLElement>(FOCUSABLE));
    if (!node.contains(document.activeElement)) (focusables()[0] ?? node).focus();

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && escape.current) {
        escape.current();
        return;
      }
      if (e.key !== "Tab") return;
      const all = focusables();
      const inside = node.contains(document.activeElement);
      if (!all.length) {
        e.preventDefault();
        return;
      }
      const first = all[0];
      const last = all[all.length - 1];
      if (e.shiftKey && (!inside || document.activeElement === first)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (!inside || document.activeElement === last)) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      for (const el of made) el.removeAttribute("inert");
      const back = returnTo.current;
      if (back instanceof HTMLElement && back.isConnected) back.focus();
      // The opener may be gone or disabled now (Reclaim, while cleaning): keep focus on the page.
      if (document.activeElement !== back) document.querySelector<HTMLElement>("main")?.focus();
    };
  }, [node]);

  return setNode;
}
