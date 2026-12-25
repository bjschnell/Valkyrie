import { useState } from "react";
import { kept } from "../lib/backlog";
import type { Item } from "../proto";
import { changeItem } from "../store";
import { usePicked } from "./HostPicker";

/** Who builds an unfinished piece of a feature: its feature orchestrator, or you (#572). Sent
 * at once, with no Undo to wait out: the orchestrator could start the piece meanwhile. */
export function Whose({ item }: { item: Item }) {
  const host = usePicked();
  const [busy, setBusy] = useState(false);
  if (item.parent == null || item.status === "shipped" || item.status === "dropped") return null;
  const mine = kept(item);
  const pick = async (on: boolean) => {
    if (busy || on === mine) return;
    setBusy(true);
    await changeItem(item.id, { do: "mine", on }, host);
    setBusy(false);
  };
  return (
    <span className="seg whose" role="radiogroup" aria-label={`Who builds #${item.number}`}>
      {[false, true].map((on) => (
        <button
          key={String(on)}
          type="button"
          role="radio"
          aria-checked={mine === on}
          className={`seg-item ${mine === on ? "on" : ""}`}
          disabled={busy}
          onClick={() => void pick(on)}
        >
          {on ? "Me" : "Feature orchestrator"}
        </button>
      ))}
    </span>
  );
}
