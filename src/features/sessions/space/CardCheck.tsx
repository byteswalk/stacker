type Props = { label: string; state: "all" | "some" | "none"; disabled: boolean; onChange: () => void };

/** A card's tick box: checked when all its items are selected, dashed when some are. */
export function CardCheck({ label, state, disabled, onChange }: Props) {
  return <label className="sp-chk" onClick={(e) => e.stopPropagation()}>
    <input type="checkbox" aria-label={label} checked={state === "all"} disabled={disabled} onChange={onChange}
      ref={(box) => { if (box) box.indeterminate = state === "some"; }} />
  </label>;
}
