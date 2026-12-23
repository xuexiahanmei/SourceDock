import { open } from "@tauri-apps/plugin-dialog";

interface Props {
  label: string;
  value: string;
  onChange: (value: string) => void;
  /** Called instead of `onChange` when the path comes from the file chooser. */
  onChoose?: (value: string) => void;
  /** Choose a folder instead of a file. */
  directory?: boolean;
  /** Where the file chooser starts when nothing has been entered. */
  startIn?: () => Promise<string>;
  placeholder?: string;
  disabled?: boolean;
}

export function PathField(props: Props) {
  const { label, value, onChange, onChoose, directory, startIn, placeholder, disabled } = props;

  async function browse() {
    const defaultPath = value || (await startIn?.());
    const chosen = await open({ directory, defaultPath, title: label });
    if (chosen) (onChoose ?? onChange)(chosen);
  }

  return (
    <label className="field">
      {label}
      <span className="with-button">
        <input
          value={value}
          placeholder={placeholder}
          disabled={disabled}
          spellCheck={false}
          onChange={(e) => onChange(e.target.value)}
        />
        <button type="button" disabled={disabled} onClick={browse}>
          瀏覽
        </button>
      </span>
    </label>
  );
}
