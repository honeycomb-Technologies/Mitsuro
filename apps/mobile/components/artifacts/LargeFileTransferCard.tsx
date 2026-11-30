import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Linking, Pressable, StyleSheet, Text, View } from "react-native";
import {
  CheckCircle2,
  Download,
  ExternalLink,
  FolderOpen,
  PackageCheck,
  ShieldAlert,
  Smartphone,
  XCircle,
} from "lucide-react-native";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import {
  addDownloadProgressListener,
  cancelNativeDownload,
  HAS_MITSURO_FILE_INSTALLER,
  installDownloadedApk,
  openInstallPermissionSettings,
  openSavedDownload,
  startNativeDownload,
  type ApkPackageInfo,
} from "../../modules/mitsuro-file-installer";
import {
  type ArtifactItem,
  artifactKindLabel,
  formatArtifactByteSize,
} from "./artifactModel";

interface LargeFileTransferCardProps {
  artifact: ArtifactItem;
  accent: string;
  icon: React.ReactNode;
}

type TransferState =
  | { phase: "idle" }
  | {
      phase: "downloading";
      downloadId: string;
      bytesWritten: number;
      totalBytes: number;
      bytesPerSecond: number;
    }
  | {
      phase: "completed";
      bytesWritten: number;
      sha256: string;
      localPath?: string;
      savedUri?: string;
      mimeType: string;
      apkInfo?: ApkPackageInfo;
      needsInstallPermission?: boolean;
      installLaunched?: boolean;
    }
  | {
      phase: "error";
      message: string;
    };

function formatTransferSpeed(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return "";
  if (bytesPerSecond < 1024 * 1024) {
    return `${(bytesPerSecond / 1024).toFixed(0)} KB/s`;
  }
  return `${(bytesPerSecond / (1024 * 1024)).toFixed(1)} MB/s`;
}

function inferFileName(artifact: ArtifactItem): string {
  const fromPath = artifact.workspacePath?.split("/").pop();
  if (fromPath && fromPath.includes(".")) return fromPath;
  if (artifact.summary && artifact.summary.includes(".")) return artifact.summary;
  return artifact.title || "download.bin";
}

export const LargeFileTransferCard = memo(function LargeFileTransferCard({
  artifact,
  accent,
  icon,
}: LargeFileTransferCardProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const isApk = artifact.kind === "apk";
  const fileName = useMemo(() => inferFileName(artifact), [artifact]);
  const kindLabel = artifactKindLabel(artifact.kind, artifact.language);
  const sizeLabel = formatArtifactByteSize(artifact.sizeBytes);
  const [transfer, setTransfer] = useState<TransferState>({ phase: "idle" });
  const activeDownloadIdRef = useRef<string | null>(null);

  useEffect(() => {
    setTransfer({ phase: "idle" });
    activeDownloadIdRef.current = null;
  }, [artifact.id, artifact.downloadUrl, artifact.previewUrl]);

  useEffect(() => {
    if (!HAS_MITSURO_FILE_INSTALLER) return;
    return addDownloadProgressListener((event) => {
      if (event.downloadId !== activeDownloadIdRef.current) return;
      if (event.status === "downloading") {
        setTransfer({
          phase: "downloading",
          downloadId: event.downloadId,
          bytesWritten: event.bytesWritten,
          totalBytes: event.totalBytes > 0 ? event.totalBytes : (artifact.sizeBytes ?? -1),
          bytesPerSecond: event.bytesPerSecond,
        });
      }
    });
  }, [artifact.sizeBytes]);

  const handleInstallNow = useCallback(async (localPath: string) => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    try {
      const outcome = await installDownloadedApk(localPath);
      setTransfer((prev) =>
        prev.phase === "completed"
          ? {
              ...prev,
              needsInstallPermission: outcome === "needs_permission",
              installLaunched: outcome === "launched",
            }
          : prev,
      );
      if (outcome === "launched") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      }
    } catch (cause) {
      setTransfer({
        phase: "error",
        message: cause instanceof Error ? cause.message : "Could not launch Android installer.",
      });
    }
  }, []);

  const handleStartTransfer = useCallback(
    async (options: { installAfter: boolean; saveToDownloads: boolean }) => {
      const downloadUrl = artifact.downloadUrl || artifact.previewUrl;
      if (!downloadUrl) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);

      if (!HAS_MITSURO_FILE_INSTALLER) {
        void Linking.openURL(downloadUrl).catch(() => {});
        return;
      }

      const downloadId = `${artifact.id}:${Date.now()}`;
      activeDownloadIdRef.current = downloadId;
      setTransfer({
        phase: "downloading",
        downloadId,
        bytesWritten: 0,
        totalBytes: artifact.sizeBytes ?? -1,
        bytesPerSecond: 0,
      });

      try {
        const result = await startNativeDownload({
          downloadId,
          url: downloadUrl,
          fileName,
          mimeType: isApk ? "application/vnd.android.package-archive" : undefined,
          saveToDownloads: options.saveToDownloads,
        });
        if (activeDownloadIdRef.current !== downloadId) return;

        let needsInstallPermission = false;
        let installLaunched = false;
        if (options.installAfter && result.localPath) {
          const outcome = await installDownloadedApk(result.localPath);
          needsInstallPermission = outcome === "needs_permission";
          installLaunched = outcome === "launched";
        }
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
        setTransfer({
          phase: "completed",
          bytesWritten: result.bytesWritten,
          sha256: result.sha256,
          localPath: result.localPath,
          savedUri: result.savedUri,
          mimeType: result.mimeType,
          apkInfo: result.apkInfo,
          needsInstallPermission,
          installLaunched,
        });
      } catch (cause) {
        if (activeDownloadIdRef.current !== downloadId) return;
        const msg = cause instanceof Error ? cause.message : "Download failed";
        if (/cancelled/i.test(msg)) {
          setTransfer({ phase: "idle" });
          return;
        }
        setTransfer({ phase: "error", message: msg });
      }
    },
    [artifact.downloadUrl, artifact.id, artifact.previewUrl, artifact.sizeBytes, fileName, isApk],
  );

  const handleCancel = useCallback(() => {
    const currentId = activeDownloadIdRef.current;
    if (currentId) {
      cancelNativeDownload(currentId);
    }
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setTransfer({ phase: "idle" });
  }, []);

  const progressRatio =
    transfer.phase === "downloading" && transfer.totalBytes > 0
      ? Math.max(0, Math.min(1, transfer.bytesWritten / transfer.totalBytes))
      : 0;
  const progressPercent = Math.round(progressRatio * 100);

  return (
    <View style={[styles.canvas, { backgroundColor: t.background }]}>
      <View
        style={[
          styles.card,
          {
            backgroundColor: t.surface,
            borderColor: t.border,
          },
        ]}
      >
        <View
          style={[
            styles.iconBadge,
            {
              backgroundColor: `${accent}18`,
              borderColor: `${accent}36`,
            },
          ]}
        >
          {icon}
        </View>

        <Text style={[styles.title, { color: t.foreground }]}>{artifact.title}</Text>
        <Text style={[styles.meta, { color: t.mutedForeground }]}>
          {[kindLabel, sizeLabel, fileName !== artifact.title ? fileName : ""]
            .filter(Boolean)
            .join(" · ")}
        </Text>

        {transfer.phase === "downloading" ? (
          <View style={styles.progressSection}>
            <View style={[styles.progressTrack, { backgroundColor: t.surfaceElevated }]}>
              <View
                style={[
                  styles.progressFill,
                  {
                    backgroundColor: accent,
                    width: transfer.totalBytes > 0 ? `${progressPercent}%` : "35%",
                  },
                ]}
              />
            </View>
            <View style={styles.progressStatsRow}>
              <Text style={[styles.progressText, { color: t.foreground }]}>
                {transfer.totalBytes > 0
                  ? `${formatArtifactByteSize(transfer.bytesWritten) || "0 B"} / ${formatArtifactByteSize(transfer.totalBytes)} (${progressPercent}%)`
                  : `${formatArtifactByteSize(transfer.bytesWritten) || "0 B"} downloaded`}
              </Text>
              {transfer.bytesPerSecond > 0 ? (
                <Text style={[styles.speedText, { color: t.mutedForeground }]}>
                  {formatTransferSpeed(transfer.bytesPerSecond)}
                </Text>
              ) : null}
            </View>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Cancel download"
              onPress={handleCancel}
              style={({ pressed }) => [
                styles.secondaryBtn,
                {
                  backgroundColor: t.surfaceElevated,
                  borderColor: t.border,
                  opacity: pressed ? 0.8 : 1,
                },
              ]}
            >
              <XCircle size={15} color={t.mutedForeground} strokeWidth={2} />
              <Text style={[styles.secondaryLabel, { color: t.foreground }]}>Cancel</Text>
            </Pressable>
          </View>
        ) : transfer.phase === "completed" ? (
          <View style={styles.completedSection}>
            {transfer.apkInfo ? (
              <View
                style={[
                  styles.infoBox,
                  { backgroundColor: t.surfaceElevated, borderColor: t.border },
                ]}
              >
                <Text style={[styles.infoHeading, { color: t.foreground }]}>
                  {transfer.apkInfo.appLabel || artifact.title}
                </Text>
                <Text style={[styles.infoSub, { color: t.mutedForeground }]}>
                  {`${transfer.apkInfo.packageName}${transfer.apkInfo.versionName ? ` · v${transfer.apkInfo.versionName}` : ""} (${transfer.apkInfo.versionCode})`}
                </Text>
                <Text style={[styles.checksumText, { color: t.mutedForeground }]}>
                  {`SHA-256 ${transfer.sha256.slice(0, 16)}…`}
                </Text>
              </View>
            ) : (
              <View
                style={[
                  styles.infoBox,
                  { backgroundColor: t.surfaceElevated, borderColor: t.border },
                ]}
              >
                <View style={styles.infoTitleRow}>
                  <CheckCircle2 size={15} color={t.success} strokeWidth={2} />
                  <Text style={[styles.infoHeading, { color: t.foreground }]}>
                    Saved to Downloads/Mitsuro
                  </Text>
                </View>
                <Text style={[styles.checksumText, { color: t.mutedForeground }]}>
                  {`${formatArtifactByteSize(transfer.bytesWritten)} · SHA-256 ${transfer.sha256.slice(0, 16)}…`}
                </Text>
              </View>
            )}

            {transfer.needsInstallPermission ? (
              <View
                style={[
                  styles.permissionBanner,
                  { backgroundColor: `${t.warning}1c`, borderColor: `${t.warning}55` },
                ]}
              >
                <ShieldAlert size={16} color={t.warning} strokeWidth={2} />
                <Text style={[styles.permissionText, { color: t.foreground }]}>
                  Allow Mitsuro under "Install unknown apps", then tap Install APK below.
                </Text>
              </View>
            ) : null}

            <View style={styles.actionsRow}>
              {isApk && transfer.localPath ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Install APK on this phone"
                  onPress={() => void handleInstallNow(transfer.localPath!)}
                  style={({ pressed }) => [
                    styles.primaryBtn,
                    { backgroundColor: accent, opacity: pressed ? 0.85 : 1 },
                  ]}
                >
                  <PackageCheck size={16} color="#ffffff" strokeWidth={2} />
                  <Text style={styles.primaryLabel}>
                    {transfer.installLaunched ? "Install Again" : "Install APK"}
                  </Text>
                </Pressable>
              ) : null}

              {transfer.needsInstallPermission ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Open Android install permission settings"
                  onPress={() => void openInstallPermissionSettings()}
                  style={({ pressed }) => [
                    styles.secondaryBtn,
                    {
                      backgroundColor: t.surfaceElevated,
                      borderColor: t.border,
                      opacity: pressed ? 0.8 : 1,
                    },
                  ]}
                >
                  <Text style={[styles.secondaryLabel, { color: t.foreground }]}>
                    Open Settings
                  </Text>
                </Pressable>
              ) : null}

              {transfer.savedUri ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Open downloaded file"
                  onPress={() =>
                    void openSavedDownload(transfer.savedUri!, transfer.mimeType)
                  }
                  style={({ pressed }) => [
                    styles.primaryBtn,
                    { backgroundColor: accent, opacity: pressed ? 0.85 : 1 },
                  ]}
                >
                  <FolderOpen size={15} color="#ffffff" strokeWidth={2} />
                  <Text style={styles.primaryLabel}>Open File</Text>
                </Pressable>
              ) : null}
            </View>
          </View>
        ) : (
          <View style={styles.idleSection}>
            {transfer.phase === "error" ? (
              <Text style={[styles.errorText, { color: t.error }]}>
                {transfer.message} (tapping again resumes from where it left off)
              </Text>
            ) : null}

            <View style={styles.actionsRow}>
              {isApk && HAS_MITSURO_FILE_INSTALLER ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Download and install APK on this phone"
                  onPress={() =>
                    void handleStartTransfer({
                      installAfter: true,
                      saveToDownloads: true,
                    })
                  }
                  style={({ pressed }) => [
                    styles.primaryBtn,
                    { backgroundColor: accent, opacity: pressed ? 0.85 : 1 },
                  ]}
                >
                  <Smartphone size={16} color="#ffffff" strokeWidth={2} />
                  <Text style={styles.primaryLabel}>Download & Install</Text>
                </Pressable>
              ) : HAS_MITSURO_FILE_INSTALLER ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Download file to phone"
                  onPress={() =>
                    void handleStartTransfer({
                      installAfter: false,
                      saveToDownloads: true,
                    })
                  }
                  style={({ pressed }) => [
                    styles.primaryBtn,
                    { backgroundColor: accent, opacity: pressed ? 0.85 : 1 },
                  ]}
                >
                  <Download size={16} color="#ffffff" strokeWidth={2} />
                  <Text style={styles.primaryLabel}>Download to Phone</Text>
                </Pressable>
              ) : (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Download file"
                  onPress={() =>
                    void handleStartTransfer({
                      installAfter: false,
                      saveToDownloads: true,
                    })
                  }
                  style={({ pressed }) => [
                    styles.primaryBtn,
                    { backgroundColor: accent, opacity: pressed ? 0.85 : 1 },
                  ]}
                >
                  <ExternalLink size={15} color="#ffffff" strokeWidth={2} />
                  <Text style={styles.primaryLabel}>Download File</Text>
                </Pressable>
              )}

              {isApk && HAS_MITSURO_FILE_INSTALLER ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Save APK to Downloads without installing"
                  onPress={() =>
                    void handleStartTransfer({
                      installAfter: false,
                      saveToDownloads: true,
                    })
                  }
                  style={({ pressed }) => [
                    styles.secondaryBtn,
                    {
                      backgroundColor: t.surfaceElevated,
                      borderColor: t.border,
                      opacity: pressed ? 0.8 : 1,
                    },
                  ]}
                >
                  <Download size={15} color={t.foreground} strokeWidth={2} />
                  <Text style={[styles.secondaryLabel, { color: t.foreground }]}>
                    Save Only
                  </Text>
                </Pressable>
              ) : null}
            </View>
          </View>
        )}
      </View>
    </View>
  );
});

const styles = StyleSheet.create({
  canvas: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    padding: 20,
  },
  card: {
    width: "100%",
    maxWidth: 420,
    borderRadius: 18,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 22,
    alignItems: "center",
    gap: 10,
  },
  iconBadge: {
    width: 60,
    height: 60,
    borderRadius: 16,
    borderWidth: 1,
    alignItems: "center",
    justifyContent: "center",
    marginBottom: 4,
  },
  title: {
    fontSize: 17,
    fontWeight: "700",
    textAlign: "center",
  },
  meta: {
    fontSize: 13,
    textAlign: "center",
  },
  idleSection: {
    width: "100%",
    alignItems: "center",
    gap: 10,
    marginTop: 8,
  },
  progressSection: {
    width: "100%",
    alignItems: "center",
    gap: 10,
    marginTop: 10,
  },
  progressTrack: {
    width: "100%",
    height: 8,
    borderRadius: 999,
    overflow: "hidden",
  },
  progressFill: {
    height: "100%",
    borderRadius: 999,
  },
  progressStatsRow: {
    width: "100%",
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    gap: 8,
  },
  progressText: {
    fontSize: 12,
    fontWeight: "600",
  },
  speedText: {
    fontSize: 12,
  },
  completedSection: {
    width: "100%",
    alignItems: "center",
    gap: 12,
    marginTop: 8,
  },
  infoBox: {
    width: "100%",
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 12,
    gap: 4,
  },
  infoTitleRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  infoHeading: {
    fontSize: 13,
    fontWeight: "600",
  },
  infoSub: {
    fontSize: 12,
  },
  checksumText: {
    fontSize: 11,
    fontFamily: "Courier",
  },
  permissionBanner: {
    width: "100%",
    borderRadius: 10,
    borderWidth: 1,
    padding: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  permissionText: {
    flex: 1,
    fontSize: 12,
    lineHeight: 17,
  },
  errorText: {
    fontSize: 12,
    textAlign: "center",
    lineHeight: 17,
  },
  actionsRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "center",
    gap: 10,
    marginTop: 4,
  },
  primaryBtn: {
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
    paddingHorizontal: 16,
    paddingVertical: 11,
    borderRadius: 12,
  },
  primaryLabel: {
    color: "#ffffff",
    fontSize: 14,
    fontWeight: "600",
  },
  secondaryBtn: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
  },
  secondaryLabel: {
    fontSize: 13,
    fontWeight: "600",
  },
});
