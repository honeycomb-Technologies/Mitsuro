import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  AppState,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import {
  Check,
  ChevronDown,
  ChevronRight,
  FileCode2,
  FolderGit2,
  GitBranch,
  GitPullRequest,
  Plus,
  RefreshCw,
  Sparkles,
  Trash2,
  Upload,
} from "lucide-react-native";
import type {
  GitBranch as GitBranchInfo,
  GitChangedFile,
  GitDiffScope,
  GitFileDiffResponse,
  GitShipMode,
  GitStatusResponse,
  GitWorktree,
} from "@mitsuro/api";

import { useConnection } from "../../hooks/useConnection";
import { useLiveSync } from "../../hooks/useStores";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import { ToolDiffViewer } from "../chat/ToolDiffViewer";

interface ToolboxChangesProps {
  visible: boolean;
  projectDirectory?: string | null;
  activeModel?: string | null;
  onChangeProjectDirectory?: (directory: string, branch?: string | null) => void;
  hideTitle?: boolean;
}

function basename(path: string): string {
  const parts = path.replace(/\/+$/, "").split("/");
  return parts[parts.length - 1] || path;
}

function statusBadgeColor(
  status: string,
  t: ReturnType<typeof useThemeContext>["theme"]["colors"],
): string {
  switch (status.toLowerCase()) {
    case "added":
    case "untracked":
    case "a":
    case "??":
      return t.success;
    case "deleted":
    case "d":
      return t.error;
    default:
      return t.warning;
  }
}

export function ToolboxChanges({
  visible,
  projectDirectory,
  activeModel,
  onChangeProjectDirectory,
  hideTitle = false,
}: ToolboxChangesProps) {
  const { client } = useConnection();
  const liveSync = useLiveSync();
  const { theme } = useThemeContext();
  const t = theme.colors;

  const [scope, setScope] = useState<GitDiffScope>("working_tree");
  const [status, setStatus] = useState<GitStatusResponse | null>(null);
  const [files, setFiles] = useState<GitChangedFile[]>([]);
  const [baseRef, setBaseRef] = useState<string | null>(null);
  const [expandedPath, setExpandedPath] = useState<string | null>(null);
  const [diffs, setDiffs] = useState<Record<string, GitFileDiffResponse>>({});
  const [diffLoadingPath, setDiffLoadingPath] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);

  // Init & Fetch
  const [initBusy, setInitBusy] = useState(false);
  const [fetchBusy, setFetchBusy] = useState(false);

  // Branch & Worktree Switcher
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [branches, setBranches] = useState<GitBranchInfo[]>([]);
  const [worktrees, setWorktrees] = useState<GitWorktree[]>([]);
  const [switcherLoading, setSwitcherLoading] = useState(false);
  const [newWorktreeName, setNewWorktreeName] = useState("");
  const [worktreeBusy, setWorktreeBusy] = useState(false);

  // Amp-style Ship composer
  const [shipOpen, setShipOpen] = useState(false);
  const [shipMode, setShipMode] = useState<GitShipMode>("direct_main");
  const [shipMessage, setShipMessage] = useState("");
  const [shipDrafting, setShipDrafting] = useState(false);
  const [shipBusy, setShipBusy] = useState(false);

  const requestIdRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      requestIdRef.current += 1;
    };
  }, []);

  const refresh = useCallback(
    async (opts?: { quiet?: boolean; targetScope?: GitDiffScope }) => {
      if (!client || !visible) {
        return;
      }
      const activeScope = opts?.targetScope ?? scope;
      const requestId = ++requestIdRef.current;
      if (!opts?.quiet) {
        setLoading(true);
      }
      setError(null);
      try {
        const [nextStatus, nextChanges] = await Promise.all([
          client.getGitStatus(projectDirectory ?? undefined),
          client.getGitChanges(projectDirectory ?? undefined, activeScope),
        ]);
        if (!mountedRef.current || requestId !== requestIdRef.current) return;
        setStatus(nextStatus);
        setFiles(nextChanges.files);
        setBaseRef(nextChanges.base_ref ?? null);
        setDiffs({});
        setExpandedPath((prev) =>
          prev && nextChanges.files.some((f) => f.path === prev) ? prev : null,
        );
      } catch (nextError) {
        if (!mountedRef.current || requestId !== requestIdRef.current) return;
        setError(
          nextError instanceof Error
            ? nextError.message
            : "Unable to load repository changes.",
        );
      } finally {
        if (mountedRef.current && requestId === requestIdRef.current) {
          setLoading(false);
        }
      }
    },
    [client, projectDirectory, scope, visible],
  );

  const loadSwitcherData = useCallback(async () => {
    if (!client || !visible || !status?.in_repo) {
      return;
    }
    setSwitcherLoading(true);
    try {
      const [branchesRes, worktreesRes] = await Promise.all([
        client.getGitBranches(projectDirectory ?? undefined),
        client.getGitWorktrees(projectDirectory ?? undefined),
      ]);
      if (!mountedRef.current) return;
      setBranches(branchesRes.branches);
      setWorktrees(worktreesRes.worktrees);
    } catch {
      // Non-fatal: keep previous switcher state if refresh fails transiently.
    } finally {
      if (mountedRef.current) {
        setSwitcherLoading(false);
      }
    }
  }, [client, projectDirectory, status?.in_repo, visible]);

  useEffect(() => {
    setNotice(null);
    setShipOpen(false);
    setShipMessage("");
    void refresh();
  }, [refresh]);

  useEffect(() => {
    if (switcherOpen && status?.in_repo) {
      void loadSwitcherData();
    }
  }, [loadSwitcherData, status?.in_repo, switcherOpen]);

  // Live invalidation from WebSocket `git_changed` events (agent turns, ships, checkouts, worktrees).
  useEffect(() => {
    if (!liveSync || !visible) return;
    return liveSync.subscribeGitChanged(() => {
      void refresh({ quiet: true });
      if (switcherOpen) {
        void loadSwitcherData();
      }
    });
  }, [liveSync, loadSwitcherData, refresh, switcherOpen, visible]);

  // Refresh when returning from background.
  useEffect(() => {
    if (!visible) return;
    const sub = AppState.addEventListener("change", (next) => {
      if (next === "active") {
        void refresh({ quiet: true });
      }
    });
    return () => sub.remove();
  }, [refresh, visible]);

  const handleScopeChange = useCallback(
    (nextScope: GitDiffScope) => {
      if (nextScope === scope) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      setScope(nextScope);
      void refresh({ targetScope: nextScope });
    },
    [refresh, scope],
  );

  const handleInitRepo = useCallback(async () => {
    if (!client || !projectDirectory || initBusy) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    setInitBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await client.initGitRepo(projectDirectory, "main", true);
      if (!mountedRef.current) return;
      setStatus(res.status);
      setNotice(
        res.already_initialized
          ? `Repository ready on ${res.branch}`
          : `Initialized Git repository on ${res.branch}`,
      );
      void refresh({ quiet: true });
    } catch (err) {
      if (!mountedRef.current) return;
      setError(err instanceof Error ? err.message : "Failed to initialize Git repository.");
    } finally {
      if (mountedRef.current) setInitBusy(false);
    }
  }, [client, initBusy, projectDirectory, refresh]);

  const handleFetch = useCallback(async () => {
    if (!client || fetchBusy) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setFetchBusy(true);
    setError(null);
    try {
      const res = await client.fetchGitRepo(projectDirectory ?? undefined);
      if (!mountedRef.current) return;
      setStatus(res.status);
      setNotice(res.fetched ? "Synced remote refs." : "No remote configured.");
      void refresh({ quiet: true });
    } catch (err) {
      if (!mountedRef.current) return;
      setError(err instanceof Error ? err.message : "Failed to fetch remote.");
    } finally {
      if (mountedRef.current) setFetchBusy(false);
    }
  }, [client, fetchBusy, projectDirectory, refresh]);

  const handleDraftShipMessage = useCallback(async () => {
    if (!client || shipDrafting) return;
    setShipDrafting(true);
    try {
      const res = await client.draftGitShipMessage(
        projectDirectory ?? undefined,
        activeModel ?? undefined,
      );
      if (!mountedRef.current) return;
      setShipMessage(res.message);
    } catch {
      // Keep user's text or leave blank so server auto-derives on ship.
    } finally {
      if (mountedRef.current) setShipDrafting(false);
    }
  }, [activeModel, client, projectDirectory, shipDrafting]);

  const handleToggleShip = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setError(null);
    setShipOpen((prev) => {
      const next = !prev;
      if (next && !shipMessage.trim() && (status?.total_changes ?? 0) > 0) {
        void handleDraftShipMessage();
      }
      return next;
    });
  }, [handleDraftShipMessage, shipMessage, status?.total_changes]);

  const handleShip = useCallback(async () => {
    if (!client || shipBusy) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    setShipBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await client.shipGitChanges({
        path: projectDirectory ?? undefined,
        message: shipMessage.trim() || undefined,
        mode: shipMode,
        cleanup_worktree: shipMode === "direct_main" && Boolean(status?.is_linked_worktree),
        model: activeModel ?? undefined,
      });
      if (!mountedRef.current) return;
      setStatus(res.status);
      setShipOpen(false);
      setShipMessage("");
      setNotice(res.pr_url ? `${res.summary} (${res.pr_url})` : res.summary);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      if (res.new_working_dir && onChangeProjectDirectory) {
        onChangeProjectDirectory(res.new_working_dir, res.branch);
      } else {
        void refresh({ quiet: true });
        if (switcherOpen) {
          void loadSwitcherData();
        }
      }
    } catch (err) {
      if (!mountedRef.current) return;
      setError(err instanceof Error ? err.message : "Ship failed.");
    } finally {
      if (mountedRef.current) setShipBusy(false);
    }
  }, [
    activeModel,
    client,
    loadSwitcherData,
    onChangeProjectDirectory,
    projectDirectory,
    refresh,
    shipBusy,
    shipMessage,
    shipMode,
    status?.is_linked_worktree,
    switcherOpen,
  ]);

  const handleCheckoutBranch = useCallback(
    async (branch: GitBranchInfo) => {
      if (!client || worktreeBusy) return;
      if (branch.is_current) {
        setSwitcherOpen(false);
        return;
      }
      if (branch.checked_out_worktree && onChangeProjectDirectory) {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        setSwitcherOpen(false);
        onChangeProjectDirectory(branch.checked_out_worktree, branch.name);
        return;
      }
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      setWorktreeBusy(true);
      setError(null);
      setNotice(null);
      try {
        const nextStatus = await client.checkoutGitBranch(
          branch.name,
          projectDirectory ?? undefined,
        );
        if (!mountedRef.current) return;
        setStatus(nextStatus);
        setSwitcherOpen(false);
        setNotice(`Switched to ${nextStatus.branch ?? branch.name}`);
        void refresh({ quiet: true });
      } catch (err) {
        if (!mountedRef.current) return;
        setError(err instanceof Error ? err.message : `Failed to switch to ${branch.name}.`);
      } finally {
        if (mountedRef.current) setWorktreeBusy(false);
      }
    },
    [client, onChangeProjectDirectory, projectDirectory, refresh, worktreeBusy],
  );

  const handleCreateWorktree = useCallback(async () => {
    const trimmed = newWorktreeName.trim();
    if (!client || !trimmed || worktreeBusy) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    setWorktreeBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await client.createGitWorktree(
        trimmed,
        projectDirectory ?? undefined,
      );
      if (!mountedRef.current) return;
      setNewWorktreeName("");
      setSwitcherOpen(false);
      setNotice(`Created worktree ${res.branch}`);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      if (onChangeProjectDirectory) {
        onChangeProjectDirectory(res.worktree_path, res.branch);
      } else {
        void loadSwitcherData();
      }
    } catch (err) {
      if (!mountedRef.current) return;
      setError(err instanceof Error ? err.message : "Failed to create worktree.");
    } finally {
      if (mountedRef.current) setWorktreeBusy(false);
    }
  }, [
    client,
    loadSwitcherData,
    newWorktreeName,
    onChangeProjectDirectory,
    projectDirectory,
    worktreeBusy,
  ]);

  const handleRemoveWorktree = useCallback(
    async (wt: GitWorktree) => {
      if (!client || worktreeBusy) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
      setWorktreeBusy(true);
      setError(null);
      setNotice(null);
      try {
        const res = await client.removeGitWorktree(
          wt.path,
          projectDirectory ?? undefined,
          true,
          false,
        );
        if (!mountedRef.current) return;
        setNotice(`Removed worktree ${basename(res.removed_path)}`);
        void loadSwitcherData();
      } catch (err) {
        if (!mountedRef.current) return;
        setError(err instanceof Error ? err.message : "Could not remove worktree.");
      } finally {
        if (mountedRef.current) setWorktreeBusy(false);
      }
    },
    [client, loadSwitcherData, projectDirectory, worktreeBusy],
  );

  const toggleFile = useCallback(
    async (file: GitChangedFile) => {
      if (expandedPath === file.path) {
        setExpandedPath(null);
        return;
      }
      setExpandedPath(file.path);
      setDiffError(null);
      if (!client || diffs[file.path]) {
        return;
      }
      setDiffLoadingPath(file.path);
      try {
        const diff = await client.getGitFileDiff(
          file.path,
          projectDirectory ?? undefined,
          scope,
        );
        if (!mountedRef.current) return;
        setDiffs((current) => ({ ...current, [file.path]: diff }));
      } catch (nextError) {
        if (!mountedRef.current) return;
        setDiffError(
          nextError instanceof Error ? nextError.message : "Unable to load this diff.",
        );
      } finally {
        if (mountedRef.current) setDiffLoadingPath(null);
      }
    },
    [client, diffs, expandedPath, projectDirectory, scope],
  );

  const { totalAdditions, totalDeletions } = useMemo(
    () =>
      files.reduce(
        (acc, file) => ({
          totalAdditions: acc.totalAdditions + file.additions,
          totalDeletions: acc.totalDeletions + file.deletions,
        }),
        { totalAdditions: 0, totalDeletions: 0 },
      ),
    [files],
  );

  const hasUncommitted = (status?.total_changes ?? 0) > 0;
  const canShip = Boolean(
    status?.in_repo &&
      (hasUncommitted ||
        (status.ahead ?? 0) > 0 ||
        status.is_linked_worktree ||
        (status.branch &&
          status.default_branch &&
          status.branch !== status.default_branch &&
          files.length > 0)),
  );
  const defaultBranchLabel = status?.default_branch ?? "main";
  const syncMetaText = useMemo(() => {
    if (!status?.in_repo) return "";
    const parts: string[] = [];
    parts.push(`${files.length} file${files.length === 1 ? "" : "s"}`);
    if (status.is_unborn_head) {
      parts.push("initial commit pending");
    } else {
      if (status.ahead > 0) parts.push(`↑${status.ahead}`);
      if (status.behind > 0) parts.push(`↓${status.behind}`);
      if (status.has_remote === false) {
        parts.push("local only");
      } else if (status.ahead === 0 && status.behind === 0 && !hasUncommitted) {
        parts.push("synced");
      }
    }
    if (scope === "branch" && baseRef) {
      parts.push(`vs ${baseRef}`);
    }
    return parts.join(" · ");
  }, [baseRef, files.length, hasUncommitted, scope, status]);

  const localBranches = useMemo(
    () => branches.filter((b) => !b.is_remote),
    [branches],
  );

  return (
    <ScrollView
      contentContainerStyle={styles.content}
      showsVerticalScrollIndicator={false}
      keyboardShouldPersistTaps="handled"
    >
      <View style={styles.headingRow}>
        <View style={styles.headingCopy}>
          {!hideTitle ? (
            <Text style={[styles.title, { color: t.foreground }]}>Changes</Text>
          ) : null}
          <Text
            numberOfLines={2}
            style={[styles.subtitle, { color: t.mutedForeground }]}
          >
            {status?.repo_root ?? projectDirectory ?? "No active project"}
          </Text>
        </View>
        {status?.in_repo && status.has_remote !== false ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Fetch remote"
            disabled={fetchBusy}
            onPress={() => void handleFetch()}
            style={[styles.iconActionButton, { borderColor: t.border }]}
          >
            {fetchBusy ? (
              <ActivityIndicator size="small" color={t.mutedForeground} />
            ) : (
              <Text style={[styles.fetchLabel, { color: t.mutedForeground }]}>Fetch</Text>
            )}
          </Pressable>
        ) : null}
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Refresh changes"
          disabled={loading}
          onPress={() => void refresh()}
          style={[styles.refreshButton, { borderColor: t.border }]}
        >
          {loading ? (
            <ActivityIndicator size="small" color={t.mutedForeground} />
          ) : (
            <RefreshCw size={16} color={t.foreground} strokeWidth={1.9} />
          )}
        </Pressable>
      </View>

      {error ? (
        <View style={[styles.banner, { borderColor: `${t.error}55`, backgroundColor: `${t.error}14` }]}>
          <Text style={[styles.error, { color: t.error }]}>{error}</Text>
        </View>
      ) : null}

      {notice ? (
        <View style={[styles.banner, { borderColor: `${t.success}55`, backgroundColor: `${t.success}14` }]}>
          <Check size={14} color={t.success} strokeWidth={2.2} />
          <Text style={[styles.noticeText, { color: t.foreground }]}>{notice}</Text>
        </View>
      ) : null}

      {status && !status.in_repo ? (
        <View style={[styles.initCard, { borderColor: t.border, backgroundColor: t.glass.backgroundElevated }]}>
          <View style={styles.initHeader}>
            <FolderGit2 size={18} color={t.pulse} strokeWidth={1.9} />
            <Text style={[styles.initTitle, { color: t.foreground }]}>
              Not a Git repository yet
            </Text>
          </View>
          <Text style={[styles.empty, { color: t.mutedForeground }]}>
            Initialize Git on main so changes, worktrees, and one-tap Ship work automatically here.
          </Text>
          {projectDirectory ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Initialize Git repository"
              disabled={initBusy}
              onPress={() => void handleInitRepo()}
              style={[styles.primaryButton, { backgroundColor: t.userMessage }]}
            >
              {initBusy ? (
                <ActivityIndicator size="small" color={t.onAccent} />
              ) : (
                <Text style={[styles.primaryButtonText, { color: t.onAccent }]}>
                  Initialize Git (main)
                </Text>
              )}
            </Pressable>
          ) : null}
        </View>
      ) : null}

      {status?.in_repo ? (
        <>
          {/* Branch & Worktree selector bar */}
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Switch branch or worktree"
            onPress={() => {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
              setSwitcherOpen((prev) => !prev);
            }}
            style={[styles.branchRow, { borderColor: t.border }]}
          >
            <GitBranch size={16} color={t.pulse} strokeWidth={2} />
            <View style={styles.branchCopy}>
              <View style={styles.branchTitleRow}>
                <Text numberOfLines={1} style={[styles.branch, { color: t.foreground }]}>
                  {status.branch ?? "Detached HEAD"}
                </Text>
                {status.is_linked_worktree ? (
                  <View style={[styles.pillBadge, { backgroundColor: `${t.pulse}24`, borderColor: `${t.pulse}44` }]}>
                    <Text style={[styles.pillBadgeText, { color: t.pulse }]}>Worktree</Text>
                  </View>
                ) : null}
              </View>
              <Text numberOfLines={1} style={[styles.detail, { color: t.mutedForeground }]}>
                {syncMetaText}
              </Text>
            </View>
            {totalAdditions > 0 || totalDeletions > 0 ? (
              <Text style={styles.diffTotals}>
                <Text style={{ color: t.success }}>+{totalAdditions}</Text>
                <Text style={{ color: t.mutedForeground }}> </Text>
                <Text style={{ color: t.error }}>−{totalDeletions}</Text>
              </Text>
            ) : null}
            {switcherOpen ? (
              <ChevronDown size={16} color={t.mutedForeground} />
            ) : (
              <ChevronRight size={16} color={t.mutedForeground} />
            )}
          </Pressable>

          {/* Expandable Worktrees & Branches Drawer */}
          {switcherOpen ? (
            <View
              style={[
                styles.switcherCard,
                { borderColor: t.border, backgroundColor: t.glass.backgroundElevated },
              ]}
            >
              <View style={styles.switcherSectionHeader}>
                <Text style={[styles.sectionLabel, { color: t.mutedForeground }]}>
                  WORKTREES
                </Text>
                {switcherLoading ? (
                  <ActivityIndicator size="small" color={t.mutedForeground} />
                ) : null}
              </View>

              {worktrees.map((wt) => {
                const label = wt.branch ?? basename(wt.path);
                return (
                  <View
                    key={wt.path}
                    style={[
                      styles.switcherRow,
                      wt.is_current && { backgroundColor: `${t.pulse}1A` },
                    ]}
                  >
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={`Open worktree ${label}`}
                      disabled={wt.is_current || worktreeBusy || !onChangeProjectDirectory}
                      onPress={() => {
                        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                        setSwitcherOpen(false);
                        onChangeProjectDirectory?.(wt.path, wt.branch);
                      }}
                      style={styles.switcherRowMain}
                    >
                      <FolderGit2
                        size={14}
                        color={wt.is_current ? t.pulse : t.mutedForeground}
                        strokeWidth={1.9}
                      />
                      <View style={styles.switcherRowCopy}>
                        <Text numberOfLines={1} style={[styles.switcherRowTitle, { color: t.foreground }]}>
                          {label}
                        </Text>
                        <Text numberOfLines={1} style={[styles.switcherRowSub, { color: t.mutedForeground }]}>
                          {wt.is_main ? "Main workspace" : basename(wt.path)}
                        </Text>
                      </View>
                      {wt.is_current ? (
                        <Check size={14} color={t.pulse} strokeWidth={2.2} />
                      ) : null}
                    </Pressable>
                    {!wt.is_main && !wt.is_current ? (
                      <Pressable
                        accessibilityRole="button"
                        accessibilityLabel={`Remove worktree ${label}`}
                        disabled={worktreeBusy}
                        onPress={() => void handleRemoveWorktree(wt)}
                        style={styles.trashButton}
                      >
                        <Trash2 size={14} color={t.mutedForeground} strokeWidth={1.8} />
                      </Pressable>
                    ) : null}
                  </View>
                );
              })}

              <View style={styles.newWorktreeRow}>
                <TextInput
                  value={newWorktreeName}
                  onChangeText={setNewWorktreeName}
                  placeholder="New worktree name…"
                  placeholderTextColor={t.mutedForeground}
                  editable={!worktreeBusy}
                  autoCapitalize="none"
                  autoCorrect={false}
                  onSubmitEditing={() => void handleCreateWorktree()}
                  style={[
                    styles.inlineInput,
                    { color: t.foreground, borderColor: t.border, backgroundColor: t.background },
                  ]}
                />
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Create worktree"
                  disabled={!newWorktreeName.trim() || worktreeBusy}
                  onPress={() => void handleCreateWorktree()}
                  style={[
                    styles.smallAccentButton,
                    {
                      backgroundColor:
                        newWorktreeName.trim() && !worktreeBusy ? t.userMessage : `${t.mutedForeground}30`,
                    },
                  ]}
                >
                  {worktreeBusy ? (
                    <ActivityIndicator size="small" color={t.onAccent} />
                  ) : (
                    <>
                      <Plus size={14} color={t.onAccent} strokeWidth={2.3} />
                      <Text style={[styles.smallAccentButtonText, { color: t.onAccent }]}>
                        Worktree
                      </Text>
                    </>
                  )}
                </Pressable>
              </View>

              {localBranches.length > 0 ? (
                <>
                  <Text style={[styles.sectionLabel, styles.sectionSpaced, { color: t.mutedForeground }]}>
                    BRANCHES
                  </Text>
                  {localBranches.slice(0, 12).map((branch) => (
                    <Pressable
                      key={branch.name}
                      accessibilityRole="button"
                      accessibilityLabel={`Checkout branch ${branch.name}`}
                      disabled={worktreeBusy}
                      onPress={() => void handleCheckoutBranch(branch)}
                      style={[
                        styles.switcherRow,
                        styles.switcherRowMain,
                        branch.is_current && { backgroundColor: `${t.pulse}1A` },
                      ]}
                    >
                      <GitBranch
                        size={14}
                        color={branch.is_current ? t.pulse : t.mutedForeground}
                        strokeWidth={1.9}
                      />
                      <Text
                        numberOfLines={1}
                        style={[styles.switcherRowTitle, styles.flex1, { color: t.foreground }]}
                      >
                        {branch.name}
                      </Text>
                      {branch.checked_out_worktree && !branch.is_current ? (
                        <Text style={[styles.switcherRowSub, { color: t.pulse }]}>
                          Open worktree →
                        </Text>
                      ) : branch.is_current ? (
                        <Check size={14} color={t.pulse} strokeWidth={2.2} />
                      ) : null}
                    </Pressable>
                  ))}
                </>
              ) : null}
            </View>
          ) : null}

          {/* Scope Toggle + Amp-style Ship trigger */}
          <View style={styles.controlsRow}>
            <View style={[styles.scopeToggle, { borderColor: t.border, backgroundColor: t.glass.backgroundElevated }]}>
              <Pressable
                accessibilityRole="tab"
                accessibilityState={{ selected: scope === "working_tree" }}
                onPress={() => handleScopeChange("working_tree")}
                style={[
                  styles.scopeOption,
                  scope === "working_tree" && { backgroundColor: `${t.pulse}24` },
                ]}
              >
                <Text
                  style={[
                    styles.scopeOptionText,
                    { color: scope === "working_tree" ? t.foreground : t.mutedForeground },
                  ]}
                >
                  Uncommitted
                </Text>
              </Pressable>
              <Pressable
                accessibilityRole="tab"
                accessibilityState={{ selected: scope === "branch" }}
                onPress={() => handleScopeChange("branch")}
                style={[
                  styles.scopeOption,
                  scope === "branch" && { backgroundColor: `${t.pulse}24` },
                ]}
              >
                <Text
                  style={[
                    styles.scopeOptionText,
                    { color: scope === "branch" ? t.foreground : t.mutedForeground },
                  ]}
                >
                  Branch
                </Text>
              </Pressable>
            </View>

            {canShip ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Ship changes"
                disabled={shipBusy}
                onPress={handleToggleShip}
                style={[
                  styles.shipTriggerButton,
                  { backgroundColor: shipOpen ? `${t.userMessage}28` : t.userMessage },
                ]}
              >
                <Upload
                  size={14}
                  color={shipOpen ? t.userMessage : t.onAccent}
                  strokeWidth={2.2}
                />
                <Text
                  style={[
                    styles.shipTriggerText,
                    { color: shipOpen ? t.userMessage : t.onAccent },
                  ]}
                >
                  {shipOpen ? "Close Ship" : `Ship → ${defaultBranchLabel}`}
                </Text>
              </Pressable>
            ) : null}
          </View>

          {/* Expandable Amp-style Ship Panel */}
          {shipOpen && canShip ? (
            <View
              style={[
                styles.shipCard,
                { borderColor: `${t.userMessage}55`, backgroundColor: t.glass.backgroundElevated },
              ]}
            >
              <View style={styles.shipModeRow}>
                <Pressable
                  accessibilityRole="radio"
                  accessibilityState={{ selected: shipMode === "direct_main" }}
                  onPress={() => setShipMode("direct_main")}
                  style={[
                    styles.shipModePill,
                    {
                      borderColor: shipMode === "direct_main" ? t.userMessage : t.border,
                      backgroundColor:
                        shipMode === "direct_main" ? `${t.userMessage}22` : "transparent",
                    },
                  ]}
                >
                  <Upload
                    size={13}
                    color={shipMode === "direct_main" ? t.userMessage : t.mutedForeground}
                    strokeWidth={2}
                  />
                  <Text
                    style={[
                      styles.shipModeText,
                      { color: shipMode === "direct_main" ? t.foreground : t.mutedForeground },
                    ]}
                  >
                    Direct to {defaultBranchLabel}
                  </Text>
                </Pressable>
                <Pressable
                  accessibilityRole="radio"
                  accessibilityState={{ selected: shipMode === "pull_request" }}
                  onPress={() => setShipMode("pull_request")}
                  style={[
                    styles.shipModePill,
                    {
                      borderColor: shipMode === "pull_request" ? t.userMessage : t.border,
                      backgroundColor:
                        shipMode === "pull_request" ? `${t.userMessage}22` : "transparent",
                    },
                  ]}
                >
                  <GitPullRequest
                    size={13}
                    color={shipMode === "pull_request" ? t.userMessage : t.mutedForeground}
                    strokeWidth={2}
                  />
                  <Text
                    style={[
                      styles.shipModeText,
                      { color: shipMode === "pull_request" ? t.foreground : t.mutedForeground },
                    ]}
                  >
                    Open PR
                  </Text>
                </Pressable>
              </View>

              {hasUncommitted ? (
                <View style={styles.commitRow}>
                  <TextInput
                    value={shipMessage}
                    onChangeText={setShipMessage}
                    placeholder={
                      shipDrafting
                        ? "Drafting commit message…"
                        : "Commit message (auto-generated if blank)"
                    }
                    placeholderTextColor={t.mutedForeground}
                    editable={!shipBusy}
                    style={[
                      styles.inlineInput,
                      { color: t.foreground, borderColor: t.border, backgroundColor: t.background },
                    ]}
                  />
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel="Draft commit message"
                    disabled={shipDrafting || shipBusy}
                    onPress={() => void handleDraftShipMessage()}
                    style={[styles.draftButton, { borderColor: t.border }]}
                  >
                    {shipDrafting ? (
                      <ActivityIndicator size="small" color={t.pulse} />
                    ) : (
                      <Sparkles size={15} color={t.pulse} strokeWidth={2} />
                    )}
                  </Pressable>
                </View>
              ) : null}

              {status.is_linked_worktree && shipMode === "direct_main" ? (
                <Text style={[styles.shipHint, { color: t.mutedForeground }]}>
                  Commits, fast-forwards onto {defaultBranchLabel}, pushes, and cleans up this worktree.
                </Text>
              ) : null}

              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Confirm ship"
                disabled={shipBusy}
                onPress={() => void handleShip()}
                style={[styles.primaryButton, { backgroundColor: t.userMessage }]}
              >
                {shipBusy ? (
                  <ActivityIndicator size="small" color={t.onAccent} />
                ) : (
                  <Text style={[styles.primaryButtonText, { color: t.onAccent }]}>
                    {shipMode === "direct_main"
                      ? hasUncommitted
                        ? `Commit & Ship to ${defaultBranchLabel}`
                        : `Ship to ${defaultBranchLabel}`
                      : "Commit, Push & Open PR"}
                  </Text>
                )}
              </Pressable>
            </View>
          ) : null}

          {files.length === 0 && !loading ? (
            <Text style={[styles.empty, { color: t.mutedForeground }]}>
              {scope === "working_tree"
                ? "Working tree is clean — all changes are committed."
                : `No branch changes ahead of ${baseRef ?? defaultBranchLabel}.`}
            </Text>
          ) : (
            <View style={[styles.fileList, { borderColor: t.border }]}>
              {files.map((file, index) => {
                const expanded = expandedPath === file.path;
                const diff = diffs[file.path];
                return (
                  <View
                    key={file.path}
                    style={[
                      styles.fileItem,
                      index > 0 && {
                        borderTopColor: t.border,
                        borderTopWidth: StyleSheet.hairlineWidth,
                      },
                    ]}
                  >
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={`${expanded ? "Collapse" : "Expand"} ${file.path}`}
                      onPress={() => void toggleFile(file)}
                      style={styles.fileRow}
                    >
                      {expanded ? (
                        <ChevronDown size={16} color={t.mutedForeground} />
                      ) : (
                        <ChevronRight size={16} color={t.mutedForeground} />
                      )}
                      <FileCode2
                        size={16}
                        color={statusBadgeColor(file.status, t)}
                        strokeWidth={1.7}
                      />
                      <View style={styles.fileCopy}>
                        <Text numberOfLines={1} style={[styles.filePath, { color: t.foreground }]}>
                          {file.path}
                        </Text>
                        <Text
                          style={[styles.fileStatus, { color: statusBadgeColor(file.status, t) }]}
                        >
                          {file.status}
                        </Text>
                      </View>
                      <Text style={styles.fileTotals}>
                        <Text style={{ color: t.success }}>+{file.additions}</Text>
                        <Text style={{ color: t.mutedForeground }}> </Text>
                        <Text style={{ color: t.error }}>−{file.deletions}</Text>
                      </Text>
                    </Pressable>

                    {expanded ? (
                      <View style={styles.diffBody}>
                        {diffLoadingPath === file.path ? (
                          <ActivityIndicator size="small" color={t.mutedForeground} />
                        ) : diffError && !diff ? (
                          <Text style={[styles.error, { color: t.error }]}>{diffError}</Text>
                        ) : diff?.binary ? (
                          <Text style={[styles.empty, { color: t.mutedForeground }]}>
                            Binary file preview is unavailable.
                          </Text>
                        ) : diff?.patch ? (
                          <>
                            <ToolDiffViewer
                              presentation={{
                                kind: "patch",
                                patch: diff.patch,
                                filePath: file.path,
                                additions: file.additions,
                                deletions: file.deletions,
                              }}
                            />
                            {diff.truncated ? (
                              <Text style={[styles.note, { color: t.mutedForeground }]}>
                                Large diff truncated for this preview.
                              </Text>
                            ) : null}
                          </>
                        ) : null}
                      </View>
                    ) : null}
                  </View>
                );
              })}
            </View>
          )}
        </>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: {
    padding: 18,
    paddingBottom: 32,
    gap: 12,
  },
  headingRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
  },
  headingCopy: {
    flex: 1,
    minWidth: 0,
  },
  title: {
    fontSize: 19,
    fontWeight: "700",
  },
  subtitle: {
    marginTop: 3,
    fontSize: 12,
    lineHeight: 16,
  },
  iconActionButton: {
    height: 36,
    paddingHorizontal: 10,
    borderRadius: 11,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  fetchLabel: {
    fontSize: 12,
    fontWeight: "600",
  },
  refreshButton: {
    width: 36,
    height: 36,
    borderRadius: 11,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  banner: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 9,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
  },
  noticeText: {
    flex: 1,
    fontSize: 12.5,
    lineHeight: 17,
    fontWeight: "500",
  },
  initCard: {
    padding: 14,
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    gap: 10,
  },
  initHeader: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  initTitle: {
    fontSize: 15,
    fontWeight: "700",
  },
  branchRow: {
    minHeight: 50,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    borderBottomWidth: StyleSheet.hairlineWidth,
    paddingBottom: 10,
  },
  branchCopy: {
    flex: 1,
    minWidth: 0,
  },
  branchTitleRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  branch: {
    fontSize: 14.5,
    fontWeight: "700",
    flexShrink: 1,
  },
  pillBadge: {
    paddingHorizontal: 6,
    paddingVertical: 1.5,
    borderRadius: 6,
    borderWidth: StyleSheet.hairlineWidth,
  },
  pillBadgeText: {
    fontSize: 10.5,
    fontWeight: "700",
  },
  detail: {
    marginTop: 2,
    fontSize: 12,
  },
  diffTotals: {
    fontSize: 12,
    fontWeight: "700",
    fontVariant: ["tabular-nums"],
  },
  switcherCard: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 14,
    padding: 12,
    gap: 6,
  },
  switcherSectionHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  sectionLabel: {
    fontSize: 10.5,
    fontWeight: "700",
    letterSpacing: 0.6,
  },
  sectionSpaced: {
    marginTop: 6,
  },
  switcherRow: {
    flexDirection: "row",
    alignItems: "center",
    borderRadius: 10,
    paddingHorizontal: 8,
    paddingVertical: 7,
    gap: 8,
  },
  switcherRowMain: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    minWidth: 0,
  },
  switcherRowCopy: {
    flex: 1,
    minWidth: 0,
  },
  switcherRowTitle: {
    fontSize: 13,
    fontWeight: "600",
  },
  switcherRowSub: {
    fontSize: 11,
    marginTop: 1,
  },
  flex1: {
    flex: 1,
  },
  trashButton: {
    padding: 6,
    borderRadius: 8,
  },
  newWorktreeRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    marginTop: 4,
  },
  inlineInput: {
    flex: 1,
    minWidth: 0,
    height: 36,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 10,
    fontSize: 13,
  },
  smallAccentButton: {
    height: 36,
    paddingHorizontal: 10,
    borderRadius: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  smallAccentButtonText: {
    fontSize: 12.5,
    fontWeight: "700",
  },
  controlsRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  scopeToggle: {
    flexDirection: "row",
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 2,
    gap: 2,
  },
  scopeOption: {
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 8,
  },
  scopeOptionText: {
    fontSize: 12,
    fontWeight: "600",
  },
  shipTriggerButton: {
    height: 34,
    paddingHorizontal: 12,
    borderRadius: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  shipTriggerText: {
    fontSize: 12.5,
    fontWeight: "700",
  },
  shipCard: {
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 12,
    gap: 10,
  },
  shipModeRow: {
    flexDirection: "row",
    gap: 8,
  },
  shipModePill: {
    flex: 1,
    height: 34,
    borderRadius: 9,
    borderWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 6,
  },
  shipModeText: {
    fontSize: 12,
    fontWeight: "600",
  },
  commitRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  draftButton: {
    width: 36,
    height: 36,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  shipHint: {
    fontSize: 11.5,
    lineHeight: 16,
  },
  primaryButton: {
    height: 40,
    borderRadius: 11,
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 14,
  },
  primaryButtonText: {
    fontSize: 13.5,
    fontWeight: "700",
  },
  fileList: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 14,
    overflow: "hidden",
  },
  fileItem: {
    minWidth: 0,
  },
  fileRow: {
    minHeight: 54,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 8,
  },
  fileCopy: {
    flex: 1,
    minWidth: 0,
  },
  filePath: {
    fontSize: 12.5,
    fontWeight: "600",
  },
  fileStatus: {
    marginTop: 2,
    fontSize: 11,
    textTransform: "capitalize",
  },
  fileTotals: {
    fontSize: 11.5,
    fontWeight: "700",
    fontVariant: ["tabular-nums"],
  },
  diffBody: {
    paddingHorizontal: 8,
    paddingBottom: 10,
    gap: 8,
  },
  note: {
    fontSize: 11,
  },
  empty: {
    fontSize: 13,
    lineHeight: 19,
  },
  error: {
    flex: 1,
    fontSize: 12.5,
    lineHeight: 18,
  },
});
