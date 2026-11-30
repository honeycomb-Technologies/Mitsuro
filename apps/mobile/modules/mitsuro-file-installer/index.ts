import { Platform } from "react-native";

export interface ApkPackageInfo {
  packageName: string;
  versionName: string;
  versionCode: number;
  appLabel: string;
}

export interface FileDownloadProgressEvent {
  downloadId: string;
  bytesWritten: number;
  totalBytes: number;
  bytesPerSecond: number;
  status: "downloading" | "completed" | "cancelled" | "error";
  localPath?: string;
  savedUri?: string;
  sha256?: string;
  apkInfo?: ApkPackageInfo;
  error?: string;
}

export interface StartDownloadOptions {
  downloadId: string;
  url: string;
  fileName: string;
  mimeType?: string;
  saveToDownloads?: boolean;
}

export interface FileDownloadResult {
  downloadId: string;
  bytesWritten: number;
  totalBytes: number;
  sha256: string;
  fileName: string;
  mimeType: string;
  localPath?: string;
  savedUri?: string;
  apkInfo?: ApkPackageInfo;
}

interface NativeMitsuroFileInstallerModule {
  canInstallPackages(): Promise<boolean>;
  openInstallPermissionSettings(): Promise<boolean>;
  installApk(localPath: string): Promise<"launched" | "needs_permission">;
  openSavedFile(uriString: string, mimeType: string): Promise<boolean>;
  cancelDownload(downloadId: string): void;
  startDownload(options: StartDownloadOptions): Promise<FileDownloadResult>;
  addListener?(
    eventName: "onDownloadProgress",
    listener: (event: FileDownloadProgressEvent) => void,
  ): { remove: () => void };
}

let nativeModule: NativeMitsuroFileInstallerModule | null = null;

if (Platform.OS === "android") {
  try {
    const { requireOptionalNativeModule } = require("expo-modules-core");
    nativeModule = requireOptionalNativeModule(
      "MitsuroFileInstaller",
    ) as NativeMitsuroFileInstallerModule | null;
  } catch {
    nativeModule = null;
  }
}

export const HAS_MITSURO_FILE_INSTALLER =
  Platform.OS === "android" && nativeModule !== null;

export async function canInstallPackages(): Promise<boolean> {
  if (!nativeModule) return false;
  return nativeModule.canInstallPackages();
}

export async function openInstallPermissionSettings(): Promise<boolean> {
  if (!nativeModule) return false;
  return nativeModule.openInstallPermissionSettings();
}

export async function startNativeDownload(
  options: StartDownloadOptions,
): Promise<FileDownloadResult> {
  if (!nativeModule) {
    throw new Error("Native file downloader is only available on Android.");
  }
  return nativeModule.startDownload(options);
}

export function cancelNativeDownload(downloadId: string): void {
  nativeModule?.cancelDownload(downloadId);
}

export async function installDownloadedApk(
  localPath: string,
): Promise<"launched" | "needs_permission"> {
  if (!nativeModule) {
    throw new Error("Native APK installer is only available on Android.");
  }
  return nativeModule.installApk(localPath);
}

export async function openSavedDownload(
  uriString: string,
  mimeType: string,
): Promise<boolean> {
  if (!nativeModule) return false;
  return nativeModule.openSavedFile(uriString, mimeType);
}

export function addDownloadProgressListener(
  listener: (event: FileDownloadProgressEvent) => void,
): () => void {
  if (!nativeModule?.addListener) return () => {};
  const sub = nativeModule.addListener("onDownloadProgress", listener);
  return () => sub.remove();
}
