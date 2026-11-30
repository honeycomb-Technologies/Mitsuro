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
  CalendarClock,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Trash2,
} from "lucide-react-native";
import type { RecurrenceV1, Schedule } from "@mitsuro/api";

import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import {
  FocusDrawer,
  ListRow,
  PillButton,
  SectionGroup,
  TonalField,
} from "../ui/primitives";

interface ToolboxSchedulesProps {
  visible: boolean;
  projectDirectory?: string | null;
  onOpenSession?: (sessionId: string) => void;
  hideTitle?: boolean;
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
  hideTitle = false,
}: ToolboxSchedulesProps) {
  const { client } = useConnection();
  const { theme } = useThemeContext();
  const t = theme.colors;

  const [schedules, setSchedules] = useState<Schedule[]>([]);
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [selectedSchedule, setSelectedSchedule] = useState<Schedule | null>(null);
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
        setSelectedSchedule((curr) => (curr?.id === updated.id ? updated : curr));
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
        setSelectedSchedule(null);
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
        setSelectedSchedule(null);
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

  const selectedPaused = selectedSchedule?.status === "paused";
  const selectedBusy =
    selectedSchedule !== null &&
    (busyId === selectedSchedule.id ||
      busyId === `run:${selectedSchedule.id}` ||
      busyId === `delete:${selectedSchedule.id}`);

  return (
    <>
      <ScrollView
        style={styles.root}
        contentContainerStyle={styles.content}
        showsVerticalScrollIndicator={false}
      >
        <View style={styles.headerRow}>
          <Text
            style={[
              hideTitle ? styles.subtitleHeader : styles.headerTitle,
              { color: hideTitle ? t.mutedForeground : t.foreground },
            ]}
          >
            {hideTitle ? "Recurring runs" : "Schedules"}
          </Text>
          <View style={styles.headerActions}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Refresh schedules"
              onPress={() => void load()}
              hitSlop={8}
              style={({ pressed }) => [styles.iconBtn, pressed && styles.pressed]}
            >
              <RefreshCw size={17} color={t.mutedForeground} strokeWidth={1.8} />
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="New schedule"
              onPress={() => {
                setMessage(null);
                setCreating(true);
              }}
              hitSlop={8}
              style={({ pressed }) => [styles.iconBtn, pressed && styles.pressed]}
            >
              <Plus size={19} color={t.foreground} strokeWidth={2} />
            </Pressable>
          </View>
        </View>

        {message ? (
          <Text style={[styles.message, { color: t.mutedForeground }]}>
            {message}
          </Text>
        ) : null}

        {loading && schedules.length === 0 ? (
          <View style={styles.center}>
            <ActivityIndicator color={t.pulse} />
          </View>
        ) : schedules.length === 0 ? (
          <View style={styles.emptyWrap}>
            <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
              No schedules yet.
            </Text>
          </View>
        ) : (
          <SectionGroup topSpacing="none">
            {schedules.map((schedule, idx) => {
              const statusColor =
                schedule.status === "enabled"
                  ? t.success
                  : schedule.status === "paused"
                    ? t.warning
                    : t.mutedForeground;
              return (
                <ListRow
                  key={schedule.id}
                  title={schedule.title}
                  subtitle={`${formatRecurrence(schedule.recurrence)} · ${formatNextFire(schedule.next_fire_at)}`}
                  value={schedule.status}
                  valueColor={statusColor}
                  icon={
                    <CalendarClock
                      size={19}
                      color={t.foreground}
                      strokeWidth={1.8}
                    />
                  }
                  chevron
                  insetDivider={idx < schedules.length - 1}
                  onPress={() => setSelectedSchedule(schedule)}
                />
              );
            })}
          </SectionGroup>
        )}
      </ScrollView>

      <FocusDrawer
        visible={creating}
        title="New schedule"
        subtitle="Run an automated prompt on a recurring schedule."
        onClose={() => setCreating(false)}
        footer={
          <PillButton
            label="Create schedule"
            loading={busyId === "create"}
            disabled={!draftTitle.trim() || !draftPrompt.trim()}
            onPress={() => void handleCreate()}
          />
        }
      >
        <TonalField
          label="Title"
          value={draftTitle}
          onChangeText={setDraftTitle}
          placeholder="Morning repo check"
          autoCapitalize="sentences"
        />

        <View style={styles.promptGroup}>
          <Text style={[styles.fieldLabel, { color: t.mutedForeground }]}>
            Prompt
          </Text>
          <View style={[styles.promptWrap, { backgroundColor: t.inputSurface }]}>
            <TextInput
              value={draftPrompt}
              onChangeText={setDraftPrompt}
              placeholder="Check git status, tests, and open PRs…"
              placeholderTextColor={`${t.mutedForeground}80`}
              multiline
              style={[styles.promptInput, { color: t.foreground }]}
            />
          </View>
        </View>

        <View style={styles.presetRow}>
          {(["daily", "weekdays"] as const).map((preset) => {
            const selected = draftPreset === preset;
            return (
              <PillButton
                key={preset}
                label={preset === "daily" ? "Daily" : "Weekdays"}
                variant={selected ? "primary" : "secondary"}
                compact
                onPress={() => setDraftPreset(preset)}
              />
            );
          })}
          <View style={[styles.timeWrap, { backgroundColor: t.inputSurface }]}>
            <TextInput
              value={draftTime}
              onChangeText={setDraftTime}
              placeholder="09:00"
              placeholderTextColor={`${t.mutedForeground}80`}
              style={[styles.timeInput, { color: t.foreground }]}
            />
          </View>
        </View>
      </FocusDrawer>

      <FocusDrawer
        visible={Boolean(selectedSchedule)}
        title={selectedSchedule?.title ?? "Schedule"}
        subtitle={
          selectedSchedule
            ? `${formatRecurrence(selectedSchedule.recurrence)} · ${formatNextFire(selectedSchedule.next_fire_at)}`
            : undefined
        }
        onClose={() => setSelectedSchedule(null)}
        footer={
          selectedSchedule ? (
            <View style={styles.drawerActions}>
              <PillButton
                label="Run now"
                icon={<Play size={15} color={t.ctaForeground} strokeWidth={2} />}
                loading={busyId === `run:${selectedSchedule.id}`}
                disabled={selectedBusy}
                onPress={() => void handleRunNow(selectedSchedule)}
              />
              <PillButton
                label={selectedPaused ? "Resume schedule" : "Pause schedule"}
                variant="secondary"
                icon={
                  selectedPaused ? (
                    <Play size={15} color={t.foreground} strokeWidth={1.9} />
                  ) : (
                    <Pause size={15} color={t.foreground} strokeWidth={1.9} />
                  )
                }
                loading={busyId === selectedSchedule.id}
                disabled={selectedBusy}
                onPress={() => void handleTogglePause(selectedSchedule)}
              />
              <PillButton
                label="Delete schedule"
                variant="destructive"
                icon={<Trash2 size={15} color={t.error} strokeWidth={1.9} />}
                loading={busyId === `delete:${selectedSchedule.id}`}
                disabled={selectedBusy}
                onPress={() => void handleDelete(selectedSchedule)}
              />
            </View>
          ) : null
        }
      >
        {selectedSchedule ? (
          <>
            <Text style={[styles.promptPreview, { color: t.foreground }]}>
              {selectedSchedule.prompt}
            </Text>
            {selectedSchedule.last_error ? (
              <Text style={[styles.errorText, { color: t.error }]}>
                {selectedSchedule.last_error}
              </Text>
            ) : null}
          </>
        ) : null}
      </FocusDrawer>
    </>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
  content: {
    paddingTop: 6,
    paddingBottom: 32,
  },
  headerRow: {
    paddingHorizontal: 20,
    paddingBottom: 8,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  headerTitle: {
    fontSize: 19,
    fontWeight: "600",
    letterSpacing: -0.2,
  },
  subtitleHeader: {
    fontSize: 13,
    fontWeight: "500",
  },
  headerActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  iconBtn: {
    width: 34,
    height: 34,
    borderRadius: 999,
    alignItems: "center",
    justifyContent: "center",
  },
  pressed: {
    opacity: 0.65,
  },
  message: {
    paddingHorizontal: 20,
    paddingBottom: 8,
    fontSize: 13,
    lineHeight: 18,
  },
  center: {
    paddingVertical: 32,
    alignItems: "center",
  },
  emptyWrap: {
    paddingHorizontal: 20,
    paddingVertical: 14,
  },
  emptyText: {
    fontSize: 14,
  },
  promptGroup: {
    gap: 7,
  },
  fieldLabel: {
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "500",
    paddingLeft: 2,
  },
  promptWrap: {
    borderRadius: 14,
    paddingHorizontal: 14,
    paddingVertical: 10,
    minHeight: 92,
  },
  promptInput: {
    fontSize: 15,
    lineHeight: 21,
    textAlignVertical: "top",
  },
  presetRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    flexWrap: "wrap",
  },
  timeWrap: {
    height: 36,
    borderRadius: 999,
    paddingHorizontal: 14,
    justifyContent: "center",
    minWidth: 82,
  },
  timeInput: {
    fontSize: 14,
    textAlign: "center",
    padding: 0,
  },
  drawerActions: {
    gap: 10,
  },
  promptPreview: {
    fontSize: 14.5,
    lineHeight: 21,
  },
  errorText: {
    fontSize: 13,
    lineHeight: 18,
  },
});
