import { goBack, useOrigin, type Origin } from "../lib/origin";
import { Back } from "./icons";

/** Back, naming where it returns to (#749). */
export function BackTo({ origin }: { origin: Origin }) {
  return (
    <button className="icon-btn back-to" aria-label={`Back to ${origin.label}`} title={`Back to ${origin.label} (q)`} onClick={() => goBack(origin)}>
      <Back />
      <span>{origin.label}</span>
    </button>
  );
}

/** A section page's way back: the session that led to it (#752), else Home. */
export function usePageBack() {
  const origin = useOrigin();
  const leave = () => (origin ? goBack(origin) : void (location.hash = "#/"));
  const button = origin ? (
    <BackTo origin={origin} />
  ) : (
    <button className="icon-btn" aria-label="Back" onClick={leave}>
      <Back />
    </button>
  );
  return { leave, button };
}
