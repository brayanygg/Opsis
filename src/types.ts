export interface LibraryDto {
  id: number;
  name: string;
  rootPath: string;
  lastScannedAt: number | null;
  seriesCount: number;
  volumeCount: number;
  imageCount: number;
}

export interface SeriesDto {
  id: number;
  libraryId: number;
  displayName: string;
  normalizedKey: string;
  parentContext: string;
  coverImageId: number | null;
  effectiveCoverImageId: number | null;
  isAutoGrouped: boolean;
  groupingLocked: boolean;
  sortOrder: number;
  volumeCount: number;
  imageCount: number;
}

export interface VolumeDto {
  id: number;
  seriesId: number;
  folderPath: string;
  folderName: string;
  orderIndex: number;
  sequenceConfidence: number;
  fileCount: number;
  coverImageId: number | null;
  effectiveCoverImageId: number | null;
  hasCustomOrder: boolean;
}

export interface ImageDto {
  id: number;
  volumeId: number;
  filePath: string;
  fileName: string;
  extension: string;
  sizeBytes: number;
  mtimeMs: number;
  width: number | null;
  height: number | null;
  exifOrientation: number;
  naturalSortKey: string;
  sortIndex: number;
  customOrder: number | null;
  contentFingerprint: string;
  thumbCacheKey: string;
  formatStatus: "ok" | "unsupported" | "corrupt" | string;
}

export interface ScanProgressPayload {
  libraryId: number | null;
  rootPath: string;
  phase:
    | "discovering"
    | "indexing"
    | "pruning"
    | "completed"
    | "cancelled"
    | "error"
    | string;
  scannedFiles: number;
  indexedFiles: number;
  skippedUnchanged: number;
  unsupportedOrCorrupt: number;
  removedFiles: number;
  totalDiscovered: number;
  currentFile: string | null;
  message: string | null;
}

export interface ScanStatusDto {
  isScanning: boolean;
  lastProgress: ScanProgressPayload | null;
}

export interface AppInfoDto {
  dbPath: string;
  thumbCacheDir: string;
  platform: string;
  version: string;
}

export interface CacheStatsDto {
  fileCount: number;
  totalBytes: number;
  maxBytes: number;
  cacheDir: string;
}

export type ViewMode = "thumbnails" | "cascade" | "detail";
