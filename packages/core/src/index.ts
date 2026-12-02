/**
 * Shared types and utilities for Nisaba.
 * Relationships, blocks, and data model.
 */

export interface Block {
  id: string;
  filePath: string;
  blockIndex: number;
  type: string;
  content: string;
  properties?: Record<string, unknown>;
}

export interface PropertyDef {
  type: 'text' | 'number' | 'date' | 'select' | 'multi_select' | 'relation' | 'checkbox';
  options?: string[];
  target_type?: string;
}

export interface Schema {
  name: string;
  version: number;
  properties: Record<string, PropertyDef>;
}

export interface ViewConfig {
  viewType: 'table' | 'kanban' | 'calendar';
  typeFilter: string;
  groupBy?: string;
  dateProperty?: string;
  columns?: string[];
}

export interface Relation {
  sourceId: string;
  targetId: string;
  type?: string;
}

export interface VaultFile {
  path: string;
  content: string;
  frontmatter: Record<string, unknown>;
  blockIds: string[];
}
