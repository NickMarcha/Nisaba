/**
 * Self-update for the Windows installer build and the AppImage.
 * Checks GitHub Releases (latest.json) once after startup. Other builds
 * (AUR, deb, rpm, portable zip) are updated another way and skip this.
 */
import { invoke } from '@tauri-apps/api/core';
import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { createLogger } from '@nisaba/logger';

const log = createLogger('updater');

export async function checkForUpdate(): Promise<void> {
  try {
    if (!(await invoke<boolean>('updater_supported'))) return;
    const update = await check();
    if (!update) return;
    const ok = window.confirm(
      `Nisaba ${update.version} is available (you have ${update.currentVersion}). Install it and restart now?`
    );
    if (!ok) return;
    await update.downloadAndInstall();
    await relaunch();
  } catch (e) {
    log.warn('Update check failed', { error: String(e) });
  }
}
