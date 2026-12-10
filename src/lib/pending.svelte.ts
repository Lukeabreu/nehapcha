import { errorText } from "./api";

/**
 * Tracks which actions are waiting on Rust and the error each one returned, so a button can be
 * busy and its error shown next to it. Nothing here changes state before Rust answers.
 */
export function createPending() {
  const busy = $state<Record<string, boolean>>({});
  const errors = $state<Record<string, string | undefined>>({});

  async function run<T>(key: string, action: () => Promise<T>): Promise<T | undefined> {
    if (busy[key]) return undefined;
    busy[key] = true;
    errors[key] = undefined;
    try {
      return await action();
    } catch (error) {
      errors[key] = errorText(error);
      return undefined;
    } finally {
      busy[key] = false;
    }
  }

  return { busy, errors, run };
}
