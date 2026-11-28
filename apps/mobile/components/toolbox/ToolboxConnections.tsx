import { memo, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  View,
} from "react-native";
import { ChevronDown, ChevronRight } from "lucide-react-native";
import type { McpServerResponse, SkillInfo } from "@mitsuro/api";

import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";

interface ToolboxConnectionsProps {
  visible: boolean;
  onOpenSettings?: () => void;
}

type SectionKey = "mcp" | "skills";
type ThemePalette = ReturnType<typeof useThemeContext>["theme"]["colors"];

const SKILLS_PAGE_SIZE = 24;

const ConnectionSection = memo(function ConnectionSection({
  title,
  summary,
  expanded: isExpanded,
  onToggle,
  colors: t,
  children,
}: {
  title: string;
  summary: string;
  expanded: boolean;
  onToggle: () => void;
  colors: ThemePalette;
  children: ReactNode;
}) {
  return (
    <View style={[styles.section, { borderColor: t.border }]}>
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: isExpanded }}
        onPress={onToggle}
        style={styles.sectionHeader}
      >
        {isExpanded ? (
          <ChevronDown size={17} color={t.mutedForeground} />
        ) : (
          <ChevronRight size={17} color={t.mutedForeground} />
        )}
        <Text style={[styles.sectionTitle, { color: t.foreground }]}>{title}</Text>
        <Text style={[styles.sectionSummary, { color: t.mutedForeground }]}>
          {summary}
        </Text>
      </Pressable>
      {isExpanded ? children : null}
    </View>
  );
});

const ToggleRow = memo(function ToggleRow({
  title,
  detail,
  value,
  disabled,
  colors: t,
  onChange,
}: {
  title: string;
  detail: string;
  value: boolean;
  disabled: boolean;
  colors: ThemePalette;
  onChange: () => void;
}) {
  return (
    <View style={[styles.itemRow, { borderTopColor: t.border }]}>
      <View style={styles.itemCopy}>
        <Text style={[styles.itemTitle, { color: t.foreground }]}>{title}</Text>
        <Text
          numberOfLines={2}
          style={[styles.itemDetail, { color: t.mutedForeground }]}
        >
          {detail}
        </Text>
      </View>
      <Switch
        accessibilityLabel={`${value ? "Disable" : "Enable"} ${title}`}
        value={value}
        disabled={disabled}
        onValueChange={onChange}
        trackColor={{ false: t.muted, true: `${t.userMessage}88` }}
        thumbColor={value ? t.userMessage : t.mutedForeground}
      />
    </View>
  );
});

const EmptyRow = memo(function EmptyRow({
  label,
  colors: t,
}: {
  label: string;
  colors: ThemePalette;
}) {
  return (
    <Text
      style={[styles.empty, { borderTopColor: t.border, color: t.mutedForeground }]}
    >
      {label}
    </Text>
  );
});

export function ToolboxConnections({ visible }: ToolboxConnectionsProps) {
  const { client } = useConnection();
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [servers, setServers] = useState<McpServerResponse[]>([]);
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [skillPageStart, setSkillPageStart] = useState(0);
  const [expanded, setExpanded] = useState<Record<SectionKey, boolean>>({
    mcp: true,
    skills: false,
  });
  const [loading, setLoading] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!client || !visible) {
      return;
    }
    let cancelled = false;
    setLoading(true);
    setMessage(null);
    void Promise.all([client.getMcpServers(), client.getSkills()])
      .then(([nextServers, nextSkills]) => {
        if (cancelled || !mountedRef.current) return;
        setServers(nextServers);
        setSkills(nextSkills);
        setSkillPageStart((current) =>
          current >= nextSkills.length ? 0 : current,
        );
      })
      .catch((error) => {
        if (cancelled || !mountedRef.current) return;
        setMessage(
          error instanceof Error ? error.message : "Unable to load connections.",
        );
      })
      .finally(() => {
        if (!cancelled && mountedRef.current) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [client, visible]);

  const connectedCount = useMemo(
    () => servers.filter((server) => server.connected).length,
    [servers],
  );
  const enabledSkillCount = useMemo(
    () => skills.filter((skill) => skill.enabled).length,
    [skills],
  );
  const visibleSkills = useMemo(
    () => skills.slice(skillPageStart, skillPageStart + SKILLS_PAGE_SIZE),
    [skillPageStart, skills],
  );

  const toggleMcpSection = useCallback(() => {
    setExpanded((current) => ({ ...current, mcp: !current.mcp }));
  }, []);

  const toggleSkillsSection = useCallback(() => {
    setExpanded((current) => ({ ...current, skills: !current.skills }));
  }, []);

  const toggleMcp = useCallback(
    async (server: McpServerResponse) => {
      if (!client) return;
      const key = `mcp:${server.name}`;
      setBusyKey(key);
      setMessage(null);
      try {
        const updated = server.connected
          ? await client.disconnectMcpServer(server.name)
          : await client.connectMcpServer(server.name);
        if (!mountedRef.current) return;
        setServers((current) =>
          current.map((entry) => (entry.name === updated.name ? updated : entry)),
        );
      } catch (error) {
        if (!mountedRef.current) return;
        setMessage(
          error instanceof Error
            ? error.message
            : `Unable to update ${server.name}.`,
        );
      } finally {
        if (mountedRef.current) setBusyKey(null);
      }
    },
    [client],
  );

  const toggleSkill = useCallback(
    async (skill: SkillInfo) => {
      if (!client) return;
      const key = `skill:${skill.name}`;
      setBusyKey(key);
      setMessage(null);
      try {
        const updated = await client.updateSkillPolicy(skill.name, {
          enabled: !skill.enabled,
        });
        if (!mountedRef.current) return;
        setSkills((current) =>
          current.map((entry) => (entry.name === updated.name ? updated : entry)),
        );
      } catch (error) {
        if (!mountedRef.current) return;
        setMessage(
          error instanceof Error
            ? error.message
            : `Unable to update ${skill.name}.`,
        );
      } finally {
        if (mountedRef.current) setBusyKey(null);
      }
    },
    [client],
  );

  const skillPageEnd = Math.min(skills.length, skillPageStart + SKILLS_PAGE_SIZE);
  const canPrevSkillPage = skillPageStart > 0;
  const canNextSkillPage = skillPageEnd < skills.length;

  return (
    <ScrollView
      contentContainerStyle={styles.content}
      showsVerticalScrollIndicator={false}
    >
      <View style={styles.heading}>
        <Text style={[styles.title, { color: t.foreground }]}>Connections</Text>
        {loading ? <ActivityIndicator size="small" color={t.mutedForeground} /> : null}
      </View>

      {message ? <Text style={[styles.message, { color: t.error }]}>{message}</Text> : null}

      <ConnectionSection
        title="MCP servers"
        summary={`${connectedCount} of ${servers.length} on`}
        expanded={expanded.mcp}
        onToggle={toggleMcpSection}
        colors={t}
      >
        {servers.length === 0 ? (
          <EmptyRow label="No MCP servers configured" colors={t} />
        ) : (
          servers.map((server) => {
            const key = `mcp:${server.name}`;
            return (
              <ToggleRow
                key={server.name}
                title={server.name}
                detail={
                  server.error ??
                  `${server.tool_count} tool${server.tool_count === 1 ? "" : "s"}`
                }
                value={server.connected}
                disabled={busyKey === key}
                colors={t}
                onChange={() => void toggleMcp(server)}
              />
            );
          })
        )}
      </ConnectionSection>

      <ConnectionSection
        title="Skills"
        summary={`${enabledSkillCount} of ${skills.length} on`}
        expanded={expanded.skills}
        onToggle={toggleSkillsSection}
        colors={t}
      >
        {skills.length === 0 ? (
          <EmptyRow label="No skills installed" colors={t} />
        ) : (
          <>
            {visibleSkills.map((skill) => {
              const key = `skill:${skill.name}`;
              return (
                <ToggleRow
                  key={skill.name}
                  title={skill.name}
                  detail={skill.description}
                  value={skill.enabled}
                  disabled={busyKey === key}
                  colors={t}
                  onChange={() => void toggleSkill(skill)}
                />
              );
            })}
            {skills.length > SKILLS_PAGE_SIZE ? (
              <View style={[styles.pagerRow, { borderTopColor: t.border }]}>
                <Text style={[styles.pagerLabel, { color: t.mutedForeground }]}>
                  {skillPageStart + 1}–{skillPageEnd} of {skills.length}
                </Text>
                <View style={styles.pagerButtons}>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel="Previous skills page"
                    disabled={!canPrevSkillPage}
                    onPress={() =>
                      setSkillPageStart((current) =>
                        Math.max(0, current - SKILLS_PAGE_SIZE),
                      )
                    }
                    style={[
                      styles.pagerBtn,
                      {
                        borderColor: t.border,
                        opacity: canPrevSkillPage ? 1 : 0.4,
                      },
                    ]}
                  >
                    <Text style={[styles.pagerBtnText, { color: t.foreground }]}>
                      Prev
                    </Text>
                  </Pressable>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel="Next skills page"
                    disabled={!canNextSkillPage}
                    onPress={() =>
                      setSkillPageStart((current) =>
                        Math.min(
                          Math.max(0, skills.length - SKILLS_PAGE_SIZE),
                          current + SKILLS_PAGE_SIZE,
                        ),
                      )
                    }
                    style={[
                      styles.pagerBtn,
                      {
                        borderColor: t.border,
                        opacity: canNextSkillPage ? 1 : 0.4,
                      },
                    ]}
                  >
                    <Text style={[styles.pagerBtnText, { color: t.foreground }]}>
                      Next
                    </Text>
                  </Pressable>
                </View>
              </View>
            ) : null}
          </>
        )}
      </ConnectionSection>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: {
    padding: 18,
    paddingBottom: 32,
    gap: 12,
  },
  heading: {
    minHeight: 30,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  title: {
    fontSize: 19,
    fontWeight: "700",
  },
  message: {
    fontSize: 12,
    lineHeight: 18,
  },
  section: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 14,
    overflow: "hidden",
  },
  sectionHeader: {
    minHeight: 54,
    flexDirection: "row",
    alignItems: "center",
    gap: 9,
    paddingHorizontal: 13,
  },
  sectionTitle: {
    flex: 1,
    fontSize: 14,
    fontWeight: "700",
  },
  sectionSummary: {
    fontSize: 12,
    fontWeight: "600",
  },
  itemRow: {
    minHeight: 62,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  itemCopy: {
    flex: 1,
    minWidth: 0,
  },
  itemTitle: {
    fontSize: 13,
    fontWeight: "600",
  },
  itemDetail: {
    marginTop: 3,
    fontSize: 11,
    lineHeight: 16,
  },
  empty: {
    paddingHorizontal: 14,
    paddingVertical: 16,
    borderTopWidth: StyleSheet.hairlineWidth,
    fontSize: 12,
  },
  pagerRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  pagerLabel: {
    fontSize: 12,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  pagerButtons: {
    flexDirection: "row",
    gap: 8,
  },
  pagerBtn: {
    paddingHorizontal: 12,
    paddingVertical: 6,
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
  },
  pagerBtnText: {
    fontSize: 12,
    fontWeight: "600",
  },
});
