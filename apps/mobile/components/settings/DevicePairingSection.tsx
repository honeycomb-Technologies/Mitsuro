import { setStringAsync } from "../../platform/clipboard";
import { router } from "expo-router";
import { useEffect, useMemo, useRef, useState } from "react";
import { AppState, Text, View } from "react-native";
import Svg, { Path, Rect } from "react-native-svg";
import { Copy, QrCode, ScanLine, Smartphone } from "lucide-react-native";
import { pairingQrGeometry } from "./pairing-qr";
import {
  MitsuroApiError,
  type PairedDevice,
  type PairingInvitation,
  pairingLink,
  pairingOrigin,
  type PairingOverview,
} from "@mitsuro/api";
import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";
import {
  FocusDrawer,
  ListRow,
  PillButton,
  SectionGroup,
  TonalField,
} from "../ui/primitives";
import { MessageBanner } from "./shared";
import { styles } from "./styles";

function InvitationQr({ value }: { value: string }) {
  const { size, path } = useMemo(() => pairingQrGeometry(value), [value]);
  return (
    <View style={styles.qrPad}>
      <Svg
        width={216}
        height={216}
        viewBox={`0 0 ${size} ${size}`}
        accessibilityLabel="One-use Mitsuro pairing QR code"
      >
        <Rect width={size} height={size} fill="white" />
        <Path d={path} fill="black" />
      </Svg>
    </View>
  );
}

/** Mounted only while Connection settings are open. Secrets stay in component memory. */
export function DevicePairingSection() {
  const { client, serverUrl, serverToken } = useConnection();
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [origin, setOrigin] = useState(serverUrl ?? "");
  const [overview, setOverview] = useState<PairingOverview | null>(null);
  const [invitation, setInvitation] = useState<PairingInvitation | null>(null);
  const [qrDrawerOpen, setQrDrawerOpen] = useState(false);
  const [selectedDevice, setSelectedDevice] = useState<PairedDevice | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [foreground, setForeground] = useState(
    AppState.currentState === "active",
  );
  const [seconds, setSeconds] = useState(0);
  const owner = !!client && !serverToken?.startsWith("mitsuro_device_");

  useEffect(() => {
    if (!owner || !client) return;
    const abort = new AbortController();
    void client
      .getServerAccess(abort.signal)
      .then((access) => {
        if (abort.signal.aborted || !access.remote_launch_url) return;
        try {
          const suggested = pairingOrigin(access.remote_launch_url);
          setOrigin((current) =>
            current === (serverUrl ?? "") && !current.startsWith("https:")
              ? suggested
              : current,
          );
        } catch {
          /* Keep the explicit address field for custom HTTPS gateways. */
        }
      })
      .catch(() => {});
    return () => abort.abort();
  }, [client, owner, serverUrl]);

  useEffect(() => {
    const subscription = AppState.addEventListener("change", (state) =>
      setForeground(state === "active"),
    );
    return () => subscription.remove();
  }, []);

  useEffect(() => {
    if (!owner || !client || !foreground) return;
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let supported = true;
    async function refresh() {
      try {
        const data = await client!.listPairedDevices(abort.signal);
        if (!abort.signal.aborted) setOverview(data);
      } catch (error) {
        if (
          error instanceof MitsuroApiError &&
          [401, 403, 404].includes(error.status)
        ) {
          supported = false;
        }
        if (!abort.signal.aborted) {
          setMessage(
            "Device pairing requires a server with pairing support and owner access.",
          );
        }
      } finally {
        if (!abort.signal.aborted && supported) {
          timer = setTimeout(refresh, 2500);
        }
      }
    }
    void refresh();
    return () => {
      abort.abort();
      clearTimeout(timer);
    };
  }, [client, owner, foreground]);

  useEffect(() => {
    if (!invitation) return;
    const tick = () => {
      const remaining = Math.max(
        0,
        invitation.expires_at - Math.floor(Date.now() / 1000),
      );
      setSeconds(remaining);
      if (!remaining) setInvitation(null);
    };
    tick();
    const timer = setInterval(tick, 1000);
    return () => clearInterval(timer);
  }, [invitation]);

  const runAction = async (work: () => Promise<unknown>) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setMessage(null);
    try {
      await work();
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "Pairing failed.");
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  const activeDevices = useMemo(
    () => (overview?.devices ?? []).filter((device) => !device.revoked_at),
    [overview?.devices],
  );

  const openPairDrawer = () => {
    setMessage(null);
    setQrDrawerOpen(true);
  };

  return (
    <>
      <SectionGroup label="Pairing" topSpacing="compact">
        {owner ? (
          <ListRow
            title="Pair another device"
            subtitle="Show a one-time QR code"
            icon={<QrCode size={21} color={t.foreground} strokeWidth={1.8} />}
            chevron
            onPress={openPairDrawer}
          />
        ) : null}
        <ListRow
          title="Scan a server QR code"
          subtitle="Connect this device using a QR code"
          icon={<ScanLine size={21} color={t.foreground} strokeWidth={1.8} />}
          chevron
          onPress={() => router.push("/pair")}
        />
      </SectionGroup>

      {overview?.pending && overview.pending.length > 0 ? (
        <SectionGroup label="Pending approval">
          {overview.pending.map((request) => (
            <View
              key={request.id}
              style={[styles.approvalBlock, { backgroundColor: t.inputSurface }]}
            >
              <Text
                style={{
                  fontSize: 15.5,
                  fontWeight: "600",
                  color: t.foreground,
                }}
              >
                {request.name}
              </Text>
              <Text style={[styles.approvalCode, { color: t.foreground }]}>
                {request.comparison_code}
              </Text>
              <Text style={[styles.drawerMeta, { color: t.mutedForeground }]}>
                Allow only if this matches your other device.
              </Text>
              <View style={styles.approvalRow}>
                <PillButton
                  label="Allow device"
                  compact
                  disabled={busy}
                  onPress={() =>
                    void runAction(async () => {
                      await client!.approvePairing(request.id);
                      setInvitation(null);
                      setOverview(await client!.listPairedDevices());
                    })
                  }
                  style={{ flex: 1 }}
                />
                <PillButton
                  label="Deny"
                  variant="destructive"
                  compact
                  disabled={busy}
                  onPress={() =>
                    void runAction(async () => {
                      await client!.cancelPairing(request.id);
                      setOverview(await client!.listPairedDevices());
                    })
                  }
                />
              </View>
            </View>
          ))}
        </SectionGroup>
      ) : null}

      {owner && activeDevices.length > 0 ? (
        <SectionGroup label="Paired devices">
          {activeDevices.map((device, index) => (
            <ListRow
              key={device.id}
              title={device.name}
              subtitle={`Expires ${new Date(device.expires_at * 1000).toLocaleDateString()}`}
              icon={<Smartphone size={20} color={t.foreground} strokeWidth={1.8} />}
              chevron
              insetDivider={index < activeDevices.length - 1}
              onPress={() => setSelectedDevice(device)}
            />
          ))}
        </SectionGroup>
      ) : null}

      <MessageBanner
        text={message}
        tone={message?.includes("copied") ? "info" : "error"}
      />

      <FocusDrawer
        visible={qrDrawerOpen}
        title="Pair a device"
        subtitle="Scan this one-time code from Mitsuro on your other device, then confirm the matching code."
        onClose={() => setQrDrawerOpen(false)}
        footer={
          <View style={styles.drawerActions}>
            {invitation ? (
              <>
                <PillButton
                  label="Copy pairing link"
                  variant="secondary"
                  icon={<Copy size={16} color={t.foreground} strokeWidth={1.9} />}
                  disabled={busy}
                  onPress={() =>
                    void runAction(async () => {
                      await setStringAsync(pairingLink(invitation));
                      setMessage("One-use pairing link copied.");
                    })
                  }
                />
                <PillButton
                  label="Done"
                  onPress={() => setQrDrawerOpen(false)}
                />
              </>
            ) : (
              <PillButton
                label="Create QR code"
                loading={busy}
                onPress={() =>
                  void runAction(async () => {
                    const destination = pairingOrigin(origin);
                    setInvitation(
                      await client!.createPairingInvitation(destination),
                    );
                  })
                }
              />
            )}
          </View>
        }
      >
        <TonalField
          label="Server address"
          value={origin}
          onChangeText={setOrigin}
          placeholder="https://your-server.ts.net"
          keyboardType="url"
          accessibilityLabel="Pairing server address"
        />

        {invitation ? (
          <>
            <InvitationQr value={pairingLink(invitation)} />
            <Text style={[styles.qrCaption, { color: t.mutedForeground }]}>
              Expires in {seconds}s · one use
            </Text>
            <PillButton
              label="Replace code"
              variant="ghost"
              compact
              disabled={busy}
              onPress={() =>
                void runAction(async () => {
                  const destination = pairingOrigin(origin);
                  await client!.cancelPairing(invitation.id);
                  setInvitation(
                    await client!.createPairingInvitation(destination),
                  );
                })
              }
            />
          </>
        ) : null}
      </FocusDrawer>

      <FocusDrawer
        visible={Boolean(selectedDevice)}
        title={selectedDevice?.name ?? "Paired device"}
        subtitle={
          selectedDevice
            ? `Access expires ${new Date(selectedDevice.expires_at * 1000).toLocaleDateString()}. Revoking signs this device out immediately.`
            : undefined
        }
        onClose={() => setSelectedDevice(null)}
        footer={
          <View style={styles.drawerActions}>
            <PillButton
              label="Revoke access"
              variant="destructive"
              loading={busy}
              onPress={() => {
                if (!selectedDevice || !client) return;
                const targetId = selectedDevice.id;
                void runAction(async () => {
                  await client.revokePairedDevice(targetId);
                  setOverview(await client.listPairedDevices());
                  setSelectedDevice(null);
                });
              }}
            />
            <PillButton
              label="Cancel"
              variant="secondary"
              onPress={() => setSelectedDevice(null)}
            />
          </View>
        }
      >
        <View />
      </FocusDrawer>
    </>
  );
}
