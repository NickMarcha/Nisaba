import { invoke } from '@tauri-apps/api/core';
import type {
  DataLayer,
  IndexedBlock,
  IndexedLink,
  Schema,
  ViewConfig,
} from '@nisaba/core/dataLayer';

export function createTauriDataLayer(vaultPath: string): DataLayer {
  return {
    async listFiles() {
      return invoke<string[]>('list_vault_files', { vaultPath });
    },

    async readFile(path: string) {
      return invoke<string>('read_file', { path });
    },

    async writeFile(path: string, content: string) {
      return invoke('write_file', { path, content });
    },

    async queryBlocks(type?: string) {
      return invoke<IndexedBlock[]>('query_blocks', {
        vaultPath,
        blockType: type || null,
      });
    },

    async queryLinks(sourceFile?: string | null, target?: string | null) {
      return invoke<IndexedLink[]>('query_links', {
        vaultPath,
        sourceFile: sourceFile ?? null,
        target: target ?? null,
      });
    },

    async loadSchemas() {
      return invoke<Record<string, Schema>>('load_schemas', { vaultPath });
    },

    async updateBlockProperty(filePath: string, key: string, value: string) {
      return invoke('update_block_property', {
        file_path: filePath,
        key,
        value,
      });
    },

    async loadViewConfig() {
      const raw = await invoke<string | null>('load_view_config', { vaultPath });
      if (!raw) return null;
      return JSON.parse(raw) as ViewConfig;
    },

    async saveViewConfig(config: ViewConfig) {
      await invoke('save_view_config', {
        vaultPath,
        configJson: JSON.stringify(config, null, 2),
      });
    },

    async indexVault() {
      return invoke('index_vault', { vaultPath });
    },
  };
}
