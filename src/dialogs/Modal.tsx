import { useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";

interface Props {
  title: string;
  /** Keeps the dialog open while its work is running. */
  locked?: boolean;
  onClose: () => void;
  children: ReactNode;
}

export function Modal({ title, locked = false, onClose, children }: Props) {
  const ref = useRef<HTMLDialogElement>(null);
  // Not `useEffect`: the focus goes back to where it was only if the dialog closes before it is
  // removed.
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);

  // Not inside a tab: when another one is shown, nobody could see the dialog, but it would still
  // keep the user from everything else.
  return createPortal(
    <dialog
      ref={ref}
      aria-label={title}
      // Whether Esc closes the dialog.
      {...{ closedby: locked ? "none" : "closerequest" }}
      onCancel={onClose}
    >
      <header>
        <h2>{title}</h2>
        <button aria-label="關閉" disabled={locked} onClick={onClose}>
          ✕
        </button>
      </header>
      {children}
    </dialog>,
    document.body,
  );
}
