import { useEffect, useState } from "react";
import { leads } from "../lib/backlog";
import type { Item } from "../proto";
import { changeItem, itemsOn, pieceReviews, statusOn, useApp } from "../store";
import { usePicked } from "./HostPicker";

/** Whether a second agent reviews the pull requests of `root`'s pieces (#635): as the
 * feature says, else as its daemon's setting does. `null` until that's read. */
export function useReviewed(root: Item): boolean | null {
  const host = usePicked();
  const open = useApp((s) => statusOn(s, host) === "open");
  const [setting, setSetting] = useState<boolean | null>(null);
  const asks = root.reviews == null;
  useEffect(() => {
    if (!asks || !open) return;
    let gone = false;
    pieceReviews(undefined, host).then(
      (on) => !gone && setSetting(on),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [asks, open, host]);
  return root.reviews ?? setting;
}

export function ReviewsCheck({ on, disabled, onPick }: { on: boolean; disabled: boolean; onPick: (on: boolean) => void }) {
  return (
    <label className="check-row reviews-check">
      <input type="checkbox" checked={on} disabled={disabled} onChange={(e) => onPick(e.target.checked)} />
      <span className="check-what">
        <span className="check-name">Have a second agent review each PR</span>
        <span className="check-about">Uses more quota. None starts near your 5-hour limit.</span>
      </span>
    </label>
  );
}

/** The same choice on a feature's item, for one already going. */
export function FeatureReviews({ item }: { item: Item }) {
  const host = usePicked();
  const shown = useApp((s) => leads(item, itemsOn(s, host)));
  return shown ? <Choice item={item} /> : null;
}

function Choice({ item }: { item: Item }) {
  const host = usePicked();
  const on = useReviewed(item);
  /** Shown at once; the item says it a moment later, or it goes back if refused. */
  const [picked, setPicked] = useState<boolean | null>(null);
  const pick = async (next: boolean) => {
    setPicked(next);
    await changeItem(item.id, { do: "reviews", on: next }, host);
    setPicked(null);
  };
  return <ReviewsCheck on={picked ?? on ?? false} disabled={picked !== null || on === null} onPick={(next) => void pick(next)} />;
}
