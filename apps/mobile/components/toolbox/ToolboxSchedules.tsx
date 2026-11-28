import { useCallback, useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import {
  Pause,
  Play,
  Plus,
  RefreshCw,
  Trash2,
  X,
} from "lucide-react-native";
import type { RecurrenceV1, Schedule } from "@mitsuro/api";

import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";

interface ToolboxSchedulesProps {
  visible: boolean;
  projectDirectory?: string | null;
  onOpenSession?: (sessionId: string) => void;
}

type RecurrencePreset = "daily" | "weekdays";

function formatRecurrence(recurrence: RecurrenceV1): string {
  switch (recurrence.kind) {
    case "once":
      return `Once · ${recurrence.at.slice(0, 16).replace("T", " ")}`;
    case "daily":
      return `Daily · ${recurrence.time.slice(0, 5)}`;
    case "weekdays":
      return `Weekdays · ${recurrence.time.slice(0, 5)}`;
    case "weekly":
      return `Weekly (${recurrence.weekdays.slice(0, 3).join(", ")}) · ${recurrence.time.slice(0, 5)}`;
    case "monthly":
      return `Monthly (day ${recurrence.day}) · ${recurrence.time.slice(0, 5)}`;
  }
}

function formatNextFire(iso?: string | null): string {
  if (!iso) return "No upcoming run";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function todayIsoDate(): string {
  const now = new Date();
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

export function ToolboxSchedules({
  visible,
  projectDirectory,
  onOpenSession,
}: ToolboxSchedulesProps) {
  const { client } = useConnection();
  const { theme } = useThemeContext();
  const t = theme.colors;
  const g = theme.colors.glass;

  const [schedules, setSchedules] = useState<Schedule[]>([]);
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [draftTitle, setDraftTitle] = useState("");
  const [draftPrompt, setDraftPrompt] = useState("");
  const [draftTime, setDraftTime] = useState("09:00");
  const [draftPreset, setDraftPreset] = useState<RecurrencePreset>("daily");
  const requestIdRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      requestIdRef.current += 1;
    };
  }, []);

  const load = useCallback(async () => {
    if (!client || !visible) return;
    const requestId = ++requestIdRef.current;
    setLoading(true);
    setMessage(null);
    try {
      const response = await client.listSchedules(50);
      if (!mountedRef.current || requestId !== requestIdRef.current) return;
      setSchedules(response.schedules ?? []);
    } catch (error) {
      if (!mountedRef.current || requestId !== requestIdRef.current) return;
      setMessage(
        error instanceof Error ? error.message : "Unable to load schedules.",
      );
    } finally {
      if (mountedRef.current && requestId === requestIdRef.current) {
        setLoading(false);
      }
    }
  }, [client, visible]);

  useEffect(() => {
    void load();
  }, [load]);

  const handleTogglePause = useCallback(
    async (schedule: Schedule) => {
      if (!client) return;
      setBusyId(schedule.id);
      setMessage(null);
      try {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        const updated =
          schedule.status === "paused"
            ? await client.resumeSchedule(schedule.id)
            : await client.pauseSchedule(schedule.id);
        setSchedules((current) =>
          current.map((item) => (item.id === updated.id ? updated : item)),
        );
      } catch (error) {
        setMessage(
          error instanceof Error
            ? error.message
            : `Unable to update "${schedule.title}".`,
        );
      } finally {
        setBusyId(null);
      }
    },
    [client],
  );

  const handleRunNow = useCallback(
    async (schedule: Schedule) => {
      if (!client) return;
      setBusyId(`run:${schedule.id}`);
      setMessage(null);
      try {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
        const result = await client.runScheduleNow(schedule.id);
        setSchedules((current) =>
          current.map((item) =>
            item.id === result.schedule.id ? result.schedule : item,
          ),
        );
        if (result.session_id && onOpenSession) {
          onOpenSession(result.session_id);
        } else {
          setMessage(`Triggered "${schedule.title}".`);
        }
      } catch (error) {
        setMessage(
          error instanceof Error
            ? error.message
            : `Unable to run "${schedule.title}".`,
        );
      } finally {
        setBusyId(null);
      }
    },
    [client, onOpenSession],
  );

  const handleDelete = useCallback(
    async (schedule: Schedule) => {
      if (!client) return;
      setBusyId(`delete:${schedule.id}`);
      setMessage(null);
      try {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
        await client.deleteSchedule(schedule.id);
        setSchedules((current) =>
          current.filter((item) => item.id !== schedule.id),
        );
      } catch (error) {
        setMessage(
          error instanceof Error
            ? error.message
            : `Unable to delete "${schedule.title}".`,
        );
      } finally {
        setBusyId(null);
      }
    },
    [client],
  );

  const handleCreate = useCallback(async () => {
    if (!client) return;
    const title = draftTitle.trim();
    const prompt = draftPrompt.trim();
    if (!title || !prompt) {
      setMessage("Title and prompt are required.");
      return;
    }
    const normalizedTime = /^\d{2}:\d{2}(:\d{2})?$/.test(draftTime.trim())
      ? draftTime.trim().length === 5
        ? `${draftTime.trim()}:00`
        : draftTime.trim()
      : "09:00:00";

    setBusyId("create");
    setMessage(null);
    try {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
      const created = await client.createSchedule({
        title,
        prompt,
        project_dir: projectDirectory ?? undefined,
        recurrence: {
          kind: draftPreset,
          start_date: todayIsoDate(),
          time: normalizedTime,
        },
        timezone:
          Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC",
      });
      setSchedules((current) => [created, ...current]);
      setDraftTitle("");
      setDraftPrompt("");
      setCreating(false);
    } catch (error) {
      setMessage(
        error instanceof Error ? error.message : "Unable to create schedule.",
      );
    } finally {
      setBusyId(null);
    }
  }, [client, draftPreset, draftPrompt, draftTime, draftTitle, projectDirectory]);

  return (
    <ScrollView
      style={styles.root}
      contentContainerStyle={styles.content}
      showsVerticalScrollIndicator={false}
    >
      <View style={styles.headerRow}>
        <Text style={[styles.headerTitle, { color: t.foreground }]}>
          Schedules
        </Text>
        <View style={styles.headerActions}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Refresh schedules"
            onPress={() => void load()}
            hitSlop={6}
            style={styles.iconBtn}
          >
            <RefreshCw size={15} color={t.mutedForeground} strokeWidth={1.8} />
          </Pressable>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={creating ? "Close new schedule" : "New schedule"}
            onPress={() => setCreating((current) => !current)}
            hitSlop={6}
            style={styles.iconBtn}
          >
            {creating ? (
              <X size={16} color={t.foreground} strokeWidth={1.9} />
            ) : (
              <Plus size={16} color={t.foreground} strokeWidth={1.9} />
            )}
          </Pressable>
        </View>
      </View>

      {message ? (
        <Text style={[styles.message, { color: t.mutedForeground }]}>
          {message}
        </Text>
      ) : null}

      {creating ? (
        <View
          style={[
            styles.card,
            { borderColor: t.border, backgroundColor: g.background },
          ]}
        >
          <Text style={[styles.formLabel, { color: t.mutedForeground }]}>
            TITLE
          </Text>
          <TextInput
            value={draftTitle}
            onChangeText={setDraftTitle}
            placeholder="Morning repo check"
            placeholderTextColor={`${t.mutedForeground}70`}
            style={[
              styles.input,
              { color: t.foreground, borderColor: t.border },
            ]}
          />
          <Text style={[styles.formLabel, { color: t.mutedForeground }]}>
            PROMPT
          </Text>
          <TextInput
            value={draftPrompt}
            onChangeText={setDraftPrompt}
            placeholder="Check git status, tests, and open PRs…"
            placeholderTextColor={`${t.mutedForeground}70`}
            multiline
            style={[
              styles.input,
              styles.promptInput,
              { color: t.foreground, borderColor: t.border },
            ]}
          />
          <View style={styles.formRow}>
            {(["daily", "weekdays"] as const).map((preset) => {
              const selected = draftPreset === preset;
              return (
                <Pressable
                  key={preset}
                  onPress={() => setDraftPreset(preset)}
                  style={[
                    styles.presetChip,
                    {
                      borderColor: selected ? t.userMessage : t.border,
                      backgroundColor: selected
                        ? `${t.userMessage}20`
                        : "transparent",
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.presetText,
                      { color: selected ? t.foreground : t.mutedForeground },
                    ]}
                  >
                    {preset === "daily" ? "Daily" : "Weekdays"}
                  </Text>
                </Pressable>
              );
            })}
            <TextInput
              value={draftTime}
              onChangeText={setDraftTime}
              placeholder="09:00"
              placeholderTextColor={`${t.mutedForeground}70`}
              style={[
                styles.timeInput,
                { color: t.foreground, borderColor: t.border },
              ]}
            />
          </View>
          <Pressable
            accessibilityRole="button"
            disabled={busyId === "create"}
            onPress={() => void handleCreate()}
            style={[
              styles.createButton,
              {
                backgroundColor: t.userMessage,
                opacity: busyId === "create" ? 0.6 : 1,
              },
            ]}
          >
            <Text style={[styles.createButtonText, { color: t.onAccent }]}>
              {busyId === "create" ? "Saving…" : "Create Schedule"}
            </Text>
          </Pressable>
        </View>
      ) : null}

      {loading && schedules.length === 0 ? (
        <View style={styles.center}>
          <ActivityIndicator color={t.thinking} />
        </View>
      ) : schedules.length === 0 ? (
        <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
          No schedules yet.
        </Text>
      ) : (
        schedules.map((schedule) => {
          const paused = schedule.status === "paused";
          const statusColor =
            schedule.status === "enabled"
              ? t.success
              : schedule.status === "paused"
                ? t.warning
                : t.mutedForeground;
          const busy =
            busyId === schedule.id ||
            busyId === `run:${schedule.id}` ||
            busyId === `delete:${schedule.id}`;

          return (
            <View
              key={schedule.id}
              style={[
                styles.card,
                { borderColor: t.border, backgroundColor: t.card },
              ]}
            >
              <View style={styles.cardTop}>
                <View style={styles.cardCopy}>
                  <Text
                    numberOfLines={1}
                    style={[styles.cardTitle, { color: t.foreground }]}
                  >
                    {schedule.title}
                  </Text>
                  <Text
                    numberOfLines={1}
                    style={[styles.cardMeta, { color: t.mutedForeground }]}
                  >
                    {formatRecurrence(schedule.recurrence)} ·{" "}
                    {formatNextFire(schedule.next_fire_at)}
                  </Text>
                </View>
                <Text style={[styles.statusBadge, { color: statusColor }]}>
                  {schedule.status}
                </Text>
              </View>

              <Text
                numberOfLines={2}
                style={[styles.cardPrompt, { color: t.mutedForeground }]}
              >
                {schedule.prompt}
              </Text>

              {schedule.last_error ? (
                <Text
                  numberOfLines={2}
                  style={[styles.errorText, { color: t.error }]}
                >
                  {schedule.last_error}
                </Text>
              ) : null}

              <View style={styles.cardActions}>
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={`Run ${schedule.title} now`}
                  disabled={busy}
                  onPress={() => void handleRunNow(schedule)}
                  style={[styles.actionBtn, { borderColor: t.border }]}
                >
                  <Play size={13} color={t.foreground} strokeWidth={2} />
                  <Text style={[styles.actionLabel, { color: t.foreground }]}>
                    Run
                  </Text>
                </Pressable>

                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={
                    paused
                      ? `Resume ${schedule.title}`
                      : `Pause ${schedule.title}`
                  }
                  disabled={busy}
                  onPress={() => void handleTogglePause(schedule)}
                  style={[styles.actionBtn, { borderColor: t.border }]}
                >
                  {paused ? (
                    <Play size={13} color={t.success} strokeWidth={2} />
                  ) : (
                    <Pause size={13} color={t.warning} strokeWidth={2} />
                  )}
                  <Text style={[styles.actionLabel, { color: t.foreground }]}>
                    {paused ? "Resume" : "Pause"}
                  </Text>
                </Pressable>

                {schedule.last_session_id && onOpenSession ? (
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={`Open latest run for ${schedule.title}`}
                    onPress={() => onOpenSession(schedule.last_session_id!)}
                    style={[styles.actionBtn, { borderColor: t.border }]}
                  >
                    <Text style={[styles.actionLabel, { color: t.thinking }]}>
                      Last run
                    </Text>
                  </Pressable>
                ) : null}

                <View style={styles.spacer} />

                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={`Delete ${schedule.title}`}
                  disabled={busy}
                  onPress={() => void handleDelete(schedule)}
                  style={[styles.iconBtn, { borderColor: t.border }]}
                >
                  <Trash2 size={14} color={t.error} strokeWidth={1.8} />
                </Pressable>
              </View>
            </View>
          );
        })
      )}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
  content: {
    paddingHorizontal: 14,
    paddingTop: 12,
    paddingBottom: 24,
    gap: 10,
  },
  headerRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  headerTitleWrap: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  headerTitle: {
    fontSize: 15,
    fontWeight: "700",
  },
  headerActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  iconBtn: {
    width: 32,
    height: 32,
    borderRadius: 9,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  message: {
    fontSize: 12,
    lineHeight: 17,
  },
  center: {
    paddingVertical: 32,
    alignItems: "center",
  },
  emptyText: {
    fontSize: 13,
    lineHeight: 19,
    textAlign: "center",
    marginTop: 28,
    paddingHorizontal: 16,
  },
  card: {
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 12,
    gap: 8,
  },
  cardTop: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
  },
  cardCopy: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  cardTitle: {
    fontSize: 14,
    fontWeight: "600",
  },
  cardMeta: {
    fontSize: 11,
    lineHeight: 15,
  },
  statusBadge: {
    fontSize: 11,
    fontWeight: "600",
    textTransform: "capitalize",
  },
  cardPrompt: {
    fontSize: 12,
    lineHeight: 17,
  },
  errorText: {
    fontSize: 11,
    lineHeight: 15,
  },
  cardActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingTop: 2,
  },
  actionBtn: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    height: 30,
    paddingHorizontal: 10,
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
  },
  actionLabel: {
    fontSize: 12,
    fontWeight: "600",
  },
  spacer: {
    flex: 1,
  },
  formLabel: {
    fontSize: 10,
    fontWeight: "700",
    letterSpacing: 0.6,
  },
  input: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 10,
    paddingHorizontal: 10,
    paddingVertical: 8,
    fontSize: 13,
  },
  promptInput: {
    minHeight: 68,
    textAlignVertical: "top",
  },
  formRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  presetChip: {
    height: 32,
    paddingHorizontal: 10,
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  presetText: {
    fontSize: 12,
    fontWeight: "600",
  },
  timeInput: {
    width: 72,
    height: 32,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 8,
    paddingHorizontal: 8,
    fontSize: 12,
    textAlign: "center",
  },
  createButton: {
    height: 36,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
    marginTop: 2,
  },
  createButtonText: {
    fontSize: 13,
    fontWeight: "700",
  },
});
