export interface LibraryDto {
  id: number;
  name: string;
  rootPath: string;
  lastScannedAt: number | null;
  seriesCount: number;
  volumeCount: number;
  imageCount: number;
}

export interface LibraryItemDto {
  seriesId: number;
  displayName: string;
  libraryId: number;
  libraryName: string;
  parentContext: string;
  volumeCount: number;
  totalImages: number;
  effectiveCoverImageId: number | null;
  coverImageId: number | null;
  singleVolumeId: number | null;
  isAutoGrouped: boolean;
  groupingLocked: boolean;
}

export interface AppSettingsDto {
  startupAutoScanLibraryId: number | null;
}

export type ScreenState =
  | { screen: "library" }
  | { screen: "series"; seriesId: number }
  | { screen: "viewer"; seriesId: number; volumeId: number };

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
  addedFolders: number;
  addedImages: number;
  updatedImages: number;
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

export type ViewMode = "detail" | "cascade" | "thumbnails";

export interface FileOpPlanRequest {
  volumeId: number;
  mode: "rename" | "move";
  targetFolder?: string | null;
  prefix?: string;
  startIndex?: number;
  zeroPad?: number;
  renameOnMove?: boolean;
}

export interface PlannedOpDto {
  imageId: number;
  opOrder: number;
  opType: string;
  sourcePath: string;
  sourceName: string;
  targetPath: string;
  targetName: string;
  tempPath: string | null;
  expectedSizeBytes: number;
  expectedMtimeMs: number;
  isNoOp: boolean;
  isCycleMember: boolean;
  isCrossDevice: boolean;
  warnings: string[];
  blockingErrors: string[];
}

export interface FileOpPlanDto {
  volumeId: number;
  mode: string;
  totalOps: number;
  activeOps: number;
  noOpCount: number;
  cycleCount: number;
  crossDeviceCount: number;
  hasBlockingErrors: boolean;
  globalWarnings: string[];
  ops: PlannedOpDto[];
}

export interface BatchSummaryDto {
  batchId: string;
  opType: string;
  status: string;
  totalOps: number;
  appliedOps: number;
  failedOps: number;
  revertedOps: number;
  createdAt: number;
  finishedAt: number | null;
}

export interface BatchExecutionResultDto {
  batchId: string;
  status: string;
  applied: number;
  failed: number;
  errors: string[];
}

export interface DeleteResultDto {
  deletedCount: number;
  failedCount: number;
  deletedImageIds: number[];
  affectedVolumeIds: number[];
  errors: string[];
}
