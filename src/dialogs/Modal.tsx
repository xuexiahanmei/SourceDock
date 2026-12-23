import { useEffect, useRef, type ReactNode } from "react";

interface Props {
  title: string;
  /** Keeps the dialog open while its work is running. */
  locked?: boolean;
  onClose: () => void;
  children: ReactNode;
}

export function Modal({ title, locked = false, onClose, children }: Props) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);

  return (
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
    </dialog>
  );
}
