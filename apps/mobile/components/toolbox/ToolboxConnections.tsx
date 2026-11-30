import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  FlatList,
  StyleSheet,
  Text,
  View,
} from "react-native";
import type { McpServerResponse, SkillInfo } from "@mitsuro/api";

import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";
import {
  ListRow,
  MitsuroSwitch,
  SectionGroup,
} from "../ui/primitives";

interface ToolboxConnectionsProps {
  visible: boolean;
  onOpenSettings?: () => void;
  hideTitle?: boolean;
}

type ThemePalette = ReturnType<typeof useThemeContext>["theme"]["colors"];

const ToggleRow = memo(function ToggleRow({
  title,
  detail,
  value,
  disabled,
  insetDivider,
  onChange,
}: {
  title: string;
  detail: string;
  value: boolean;
  disabled: boolean;
  insetDivider?: boolean;
  onChange: () => void;
}) {
  return (
    <ListRow
      title={title}
      subtitle={detail}
      insetDivider={insetDivider}
      trailing={
        <MitsuroSwitch
          accessibilityLabel={`${value ? "Disable" : "Enable"} ${title}`}
          value={value}
          disabled={disabled}
          onValueChange={onChange}
        />
      }
    />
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
    <Text style={[styles.empty, { color: t.mutedForeground }]}>{label}</Text>
  );
});

export function ToolboxConnections({
  visible,
  hideTitle = false,
}: ToolboxConnectionsProps) {
  const { client } = useConnection();
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [servers, setServers] = useState<McpServerResponse[]>([]);
  const [skills, setSkills] = useState<SkillInfo[]>([]);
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

  const renderSkill = useCallback(
    ({ item, index }: { item: SkillInfo; index: number }) => {
      const key = `skill:${item.name}`;
      return (
        <ToggleRow
          title={item.name}
          detail={item.description}
          value={item.enabled}
          disabled={busyKey === key}
          insetDivider={index < skills.length - 1}
          onChange={() => void toggleSkill(item)}
        />
      );
    },
    [busyKey, skills.length, toggleSkill],
  );

  const keyExtractor = useCallback(
    (skill: SkillInfo) => `${skill.source}:${skill.name}`,
    [],
  );

  const listHeader = (
    <>
      {!hideTitle || loading ? (
        <View style={styles.heading}>
          {!hideTitle ? (
            <Text style={[styles.title, { color: t.foreground }]}>
              Connections
            </Text>
          ) : (
            <Text style={[styles.refreshing, { color: t.mutedForeground }]}>
              Refreshing…
            </Text>
          )}
          {loading ? (
            <ActivityIndicator size="small" color={t.pulse} />
          ) : null}
        </View>
      ) : null}

      {message ? (
        <Text style={[styles.message, { color: t.error }]}>{message}</Text>
      ) : null}

      <SectionGroup
        label={`MCP servers · ${connectedCount} of ${servers.length} on`}
        topSpacing="compact"
      >
        {servers.length === 0 ? (
          <EmptyRow label="No MCP servers configured" colors={t} />
        ) : (
          servers.map((server, idx) => {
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
                insetDivider={idx < servers.length - 1}
                onChange={() => void toggleMcp(server)}
              />
            );
          })
        )}
      </SectionGroup>

      <View style={styles.skillsHeading}>
        <Text style={[styles.skillsHeadingText, { color: t.mutedForeground }]}>
          Skills · {enabledSkillCount} of {skills.length} on
        </Text>
      </View>
    </>
  );

  return (
    <FlatList
      style={styles.list}
      contentContainerStyle={styles.content}
      data={skills}
      keyExtractor={keyExtractor}
      renderItem={renderSkill}
      ListHeaderComponent={listHeader}
      ListEmptyComponent={
        <EmptyRow label="No skills installed" colors={t} />
      }
      initialNumToRender={16}
      maxToRenderPerBatch={12}
      windowSize={7}
      showsVerticalScrollIndicator={false}
    />
  );
}

const styles = StyleSheet.create({
  list: {
    flex: 1,
  },
  content: {
    paddingTop: 6,
    paddingBottom: 32,
  },
  heading: {
    minHeight: 36,
    paddingHorizontal: 20,
    paddingBottom: 6,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  title: {
    fontSize: 19,
    fontWeight: "600",
    letterSpacing: -0.2,
  },
  refreshing: {
    fontSize: 13,
  },
  message: {
    paddingHorizontal: 20,
    paddingVertical: 6,
    fontSize: 13,
    lineHeight: 18,
  },
  skillsHeading: {
    paddingHorizontal: 20,
    paddingTop: 22,
    paddingBottom: 6,
  },
  skillsHeadingText: {
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "600",
    letterSpacing: 0.1,
  },
  empty: {
    paddingHorizontal: 20,
    paddingVertical: 14,
    fontSize: 14,
  },
});
