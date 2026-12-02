/**
 * Data layer abstraction for Nisaba.
 * Desktop and web use the same UI; only the data layer differs.
 */

export interface IndexedBlock {
  id: string;
  file_path: string;
  block_index: number;
  block_type: string | null;
  content: string;
  properties?: string | null;
}

export interface IndexedLink {
  source_file: string;
  target: string;
  relation_key: string | null;
}

export interface SchemaProperty {
  type?: string;
  options?: string[];
  target_type?: string;
}

export interface Schema {
  name: string;
  version?: number;
  properties?: Record<string, SchemaProperty>;
}

export interface BlocksViewConfig {
  columns?: string[];
  viewType?: 'table' | 'kanban' | 'calendar';
  groupBy?: string;
  dateProperty?: string;
}

export interface ViewConfig {
  blocks?: BlocksViewConfig;
}

export interface DataLayer {
  listFiles(): Promise<string[]>;
  readFile(path: string): Promise<string>;
  writeFile(path: string, content: string): Promise<void>;
  queryBlocks(type?: string): Promise<IndexedBlock[]>;
  queryLinks(sourceFile?: string | null, target?: string | null): Promise<IndexedLink[]>;
  loadSchemas(): Promise<Record<string, Schema>>;
  updateBlockProperty(filePath: string, key: string, value: string): Promise<void>;
  loadViewConfig(): Promise<ViewConfig | null>;
  saveViewConfig(config: ViewConfig): Promise<void>;
  indexVault(): Promise<void>;
}
