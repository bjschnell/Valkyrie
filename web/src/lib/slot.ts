// What one view had open, kept across a remount of that view. App mounts the
// session view in a different place at phone and desktop width, so crossing
// the breakpoint mounts a new one (#329); this is how it picks up where the
// last one was. Only the last owner's value is kept: another owner's is gone.

export class Slot<T> {
  private held: { owner: number; value: T } | null = null;

  /** What `owner` last kept, if it was the last to keep anything. */
  get(owner: number): T | null {
    return this.held?.owner === owner ? this.held.value : null;
  }

  keep(owner: number, value: T): void {
    this.held = { owner, value };
  }
}
