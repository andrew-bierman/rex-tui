import { createBridge, type RexOrcaBridge } from "./bridge";
import type { OrcaWorkerApi } from "./types";

let activeBridge: RexOrcaBridge | null = null;

export default async function activate(orca: OrcaWorkerApi): Promise<void> {
  if (activeBridge) {
    await activeBridge.stop();
  }
  activeBridge = createBridge(orca);
  await activeBridge.start();
}

export async function deactivate(): Promise<void> {
  if (activeBridge) {
    await activeBridge.stop();
    activeBridge = null;
  }
}
