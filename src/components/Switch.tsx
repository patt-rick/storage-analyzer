import { useId, type ReactNode } from "react";

/** An on/off setting: a `role="switch"` button named by its label text. */
export function Switch(props: {
  checked: boolean;
  onChange: (on: boolean) => void;
  label: ReactNode;
  hint?: ReactNode;
}) {
  const labelId = useId();
  const buttonId = useId();
  const hintId = useId();
  return (
    <div className="set-row">
      <div className="set-text">
        <label id={labelId} htmlFor={buttonId}>
          {props.label}
        </label>
        {props.hint && (
          <div id={hintId} className="muted small">
            {props.hint}
          </div>
        )}
      </div>
      <button
        type="button"
        id={buttonId}
        role="switch"
        className="switch"
        aria-checked={props.checked}
        aria-labelledby={labelId}
        aria-describedby={props.hint ? hintId : undefined}
        onClick={() => props.onChange(!props.checked)}
      />
    </div>
  );
}
