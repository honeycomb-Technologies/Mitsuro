import {
  clearPairingIntent,
  completePairingConnection,
  getPairingIntent,
  receivePairingIntent,
  requestPairingScreen,
  savePairingClaim,
  subscribePairingIntent,
} from "../platform/pairing-intent";
import { platformFetch } from "../platform/fetch";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  ActivityIndicator,
  AppState,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";
import { CameraView, useCameraPermissions } from "expo-camera";
import { useRouter } from "expo-router";
import {
  type PairingClaim,
  pairingRequest,
  type PairingStatus,
} from "@mitsuro/api";
import { useConnection } from "../hooks/useConnection";
import { useThemeContext } from "../hooks/useTheme";

export default function PairScreen() {
  const router = useRouter();
  const { connect, isConfigured } = useConnection();
  const { theme } = useThemeContext();
  const [permission, requestPermission] = useCameraPermissions();
  const [scanning, setScanning] = useState(false);
  const [foreground, setForeground] = useState(
    AppState.currentState === "active",
  );
  const [link, setLink] = useState("");
  const [name, setName] = useState(
    Platform.OS === "ios"
      ? "iPhone / iPad"
      : Platform.OS === "android"
        ? "Android"
        : "Browser",
  );
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const active = useRef<AbortController | null>(null);
  const mounted = useRef(true);
  const claimBusy = useRef(false);

  const loadCode = (value: string) => {
    try {
      if (!receivePairingIntent(value)) throw new Error("Invalid code");
      active.current?.abort();
      setApproved(false);
      setLink("");
      setScanning(false);
      setMessage("");
    } catch {
      setMessage("This is not a valid Mitsuro pairing code.");
    }
  };

  const intent = useSyncExternalStore(
    subscribePairingIntent,
    getPairingIntent,
    getPairingIntent,
  );
  const [approved, setApproved] = useState(false);
  const [retry, setRetry] = useState(0);
  const destination = intent?.destination ?? null;
  const claim = intent?.claim ?? null;

  useEffect(() => {
    mounted.current = true;
    requestPairingScreen();
    const state = AppState.addEventListener("change", (value) => {
      setForeground(value === "active");
      if (value !== "active") setScanning(false);
    });
    return () => {
      mounted.current = false;
      active.current?.abort();
      state.remove();
    };
  }, []);

  useEffect(() => {
    if (!intent || !claim || !destination || !foreground) return;
    const abort = new AbortController();
    active.current = abort;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const status = await pairingRequest<PairingStatus>(
          destination.origin,
          "status",
          abort.signal,
          { credential: claim.credential },
          platformFetch as typeof fetch | undefined,
        );
        if (abort.signal.aborted) return;
        if (status.status === "approved") {
          setApproved(true);
          const connected = await completePairingConnection(intent, connect);
          if (connected && !getPairingIntent()) {
            router.replace("/");
            return;
          }
          if (!abort.signal.aborted) {
            if (connected) router.replace("/");
            else {
              setMessage(
                "Pairing approved, but connection failed. Tap Retry connection.",
              );
            }
          }
          return;
        }
        if (status.status === "unavailable") {
          throw new Error("Pairing was denied or expired. Create a new code.");
        }
        if (Date.now() >= claim.expires_at * 1000) {
          throw new Error("Pairing expired. Create a new code on your server.");
        }
        timer = setTimeout(poll, 2000);
      } catch (error) {
        if (!abort.signal.aborted) {
          setMessage(
            error instanceof Error ? error.message : "Pairing failed.",
          );
        }
      }
    };
    void poll();
    return () => {
      abort.abort();
      clearTimeout(timer);
    };
  }, [intent, claim, destination, foreground, connect, router, retry]);

  const t = theme.colors;
  const g = theme.colors.glass;

  const primaryButton = (label: string, action: () => void, disabled = busy) => (
    <Pressable
      accessibilityRole="button"
      disabled={disabled}
      onPress={action}
      style={({ pressed }) => [
        styles.primaryButton,
        {
          backgroundColor: pressed ? t.userMessage + "cc" : t.userMessage,
          opacity: disabled ? 0.5 : 1,
        },
      ]}
    >
      {busy && disabled ? (
        <ActivityIndicator color={t.onAccent} size="small" />
      ) : (
        <Text style={[styles.primaryButtonText, { color: t.onAccent }]}>
          {label}
        </Text>
      )}
    </Pressable>
  );

  const secondaryButton = (
    label: string,
    action: () => void,
    disabled = busy,
  ) => (
    <Pressable
      accessibilityRole="button"
      disabled={disabled}
      onPress={action}
      style={({ pressed }) => [
        styles.secondaryButton,
        {
          backgroundColor: pressed ? g.border : g.background,
          borderColor: g.border,
          opacity: disabled ? 0.5 : 1,
        },
      ]}
    >
      <Text style={[styles.secondaryButtonText, { color: t.foreground }]}>
        {label}
      </Text>
    </Pressable>
  );

  return (
    <SafeAreaView style={[styles.root, { backgroundColor: t.background }]}>
      <ScrollView
        contentContainerStyle={styles.scrollContent}
        keyboardShouldPersistTaps="handled"
      >
        <Text style={[styles.title, { color: t.foreground }]}>
          Pair with your server
        </Text>
        <Text style={[styles.subtitle, { color: t.mutedForeground }]}>
          Show a pairing QR code in Mitsuro Desktop (Settings → Connection) or
          run /pair in the Mitsuro TUI.
        </Text>

        {!claim && (
          <View style={styles.section}>
            {primaryButton(
              scanning ? "Hide camera" : "Scan QR code",
              () => {
                if (scanning) {
                  setScanning(false);
                  return;
                }
                void (async () => {
                  const access = permission?.granted
                    ? permission
                    : await requestPermission();
                  if (access.granted && mounted.current) setScanning(true);
                  else {
                    setMessage(
                      "Camera access is needed to scan. You can also paste a pairing link below.",
                    );
                  }
                })();
              },
              false,
            )}

            {scanning && foreground && permission?.granted && (
              <View
                style={[styles.cameraFrame, { borderColor: t.userMessage }]}
              >
                <CameraView
                  style={styles.camera}
                  barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
                  onBarcodeScanned={({ data }) => loadCode(data)}
                />
              </View>
            )}

            <View
              style={[
                styles.card,
                { backgroundColor: g.background, borderColor: g.border },
              ]}
            >
              <Text style={[styles.label, { color: t.mutedForeground }]}>
                Or paste a one-use pairing link
              </Text>
              <TextInput
                accessibilityLabel="Pairing link"
                placeholder="mitsuro://pair#v=1&..."
                placeholderTextColor={t.mutedForeground + "80"}
                value={link}
                onChangeText={setLink}
                autoCapitalize="none"
                autoCorrect={false}
                secureTextEntry
                style={[
                  styles.input,
                  { color: t.foreground, borderColor: t.border },
                ]}
              />
              {secondaryButton(
                "Read pairing link",
                () => loadCode(link),
                busy || !link.trim(),
              )}
            </View>
          </View>
        )}

        {destination && (
          <View
            style={[
              styles.card,
              { backgroundColor: g.background, borderColor: g.border },
            ]}
          >
            <Text style={[styles.label, { color: t.mutedForeground }]}>
              Server
            </Text>
            <Text style={[styles.originText, { color: t.foreground }]}>
              {destination.origin}
            </Text>

            {!claim ? (
              <>
                <Text
                  style={[
                    styles.label,
                    { color: t.mutedForeground, marginTop: 8 },
                  ]}
                >
                  Device name
                </Text>
                <TextInput
                  accessibilityLabel="Device name"
                  value={name}
                  onChangeText={setName}
                  maxLength={80}
                  style={[
                    styles.input,
                    { color: t.foreground, borderColor: t.border },
                  ]}
                />
                <Text style={[styles.helper, { color: t.mutedForeground }]}>
                  Continue only if this is your server. Your current connection
                  updates after you approve this code on your computer.
                </Text>
                {primaryButton(
                  busy ? "Requesting…" : "Request pairing",
                  () => {
                    if (claimBusy.current) return;
                    claimBusy.current = true;
                    setBusy(true);
                    setMessage("");
                    const abort = new AbortController();
                    active.current?.abort();
                    active.current = abort;
                    void pairingRequest<PairingClaim>(
                      destination.origin,
                      "claim",
                      abort.signal,
                      { secret: destination.secret, name },
                      platformFetch as typeof fetch | undefined,
                    )
                      .then((value) => {
                        if (!abort.signal.aborted && intent) {
                          savePairingClaim(intent, value);
                        }
                      })
                      .catch((error) => {
                        if (!abort.signal.aborted) {
                          setMessage(
                            error instanceof Error
                              ? error.message
                              : "Pairing failed.",
                          );
                        }
                      })
                      .finally(() => {
                        claimBusy.current = false;
                        if (mounted.current) setBusy(false);
                      });
                  },
                )}
              </>
            ) : (
              <View style={styles.codeSection}>
                <Text style={[styles.label, { color: t.mutedForeground }]}>
                  Confirmation code
                </Text>
                <View
                  style={[
                    styles.codeBadge,
                    { borderColor: t.userMessage, backgroundColor: t.background },
                  ]}
                >
                  <Text style={[styles.codeText, { color: t.foreground }]}>
                    {claim.comparison_code}
                  </Text>
                </View>
                <Text style={[styles.helper, { color: t.mutedForeground }]}>
                  Confirm this code matches on your Desktop or TUI, then press
                  Approve there. Waiting for approval…
                </Text>
              </View>
            )}
          </View>
        )}

        {approved &&
          !!message &&
          primaryButton(
            "Retry connection",
            () => {
              setMessage("");
              setRetry((value) => value + 1);
            },
            false,
          )}

        {!!message && (
          <Text
            accessibilityRole="alert"
            style={[styles.alert, { color: t.error }]}
          >
            {message}
          </Text>
        )}

        {secondaryButton(
          "Cancel",
          () => {
            active.current?.abort();
            clearPairingIntent();
            if (router.canGoBack()) router.back();
            else router.replace(isConfigured ? "/" : "/onboarding");
          },
          false,
        )}
      </ScrollView>
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
  scrollContent: {
    padding: 24,
    paddingTop: 32,
    gap: 16,
    flexGrow: 1,
  },
  title: {
    fontSize: 28,
    fontWeight: "700",
  },
  subtitle: {
    fontSize: 15,
    lineHeight: 22,
  },
  section: {
    gap: 14,
  },
  card: {
    borderWidth: 1,
    borderRadius: 14,
    padding: 16,
    gap: 10,
  },
  label: {
    fontSize: 12,
    fontWeight: "600",
    textTransform: "uppercase",
    letterSpacing: 0.6,
  },
  originText: {
    fontSize: 15,
    fontWeight: "600",
  },
  helper: {
    fontSize: 14,
    lineHeight: 20,
  },
  input: {
    borderWidth: 1,
    borderRadius: 10,
    paddingHorizontal: 12,
    paddingVertical: 11,
    fontSize: 15,
  },
  cameraFrame: {
    height: 300,
    borderRadius: 16,
    overflow: "hidden",
    borderWidth: 2,
  },
  camera: {
    flex: 1,
  },
  codeSection: {
    alignItems: "center",
    gap: 10,
    paddingVertical: 8,
  },
  codeBadge: {
    borderWidth: 2,
    borderRadius: 12,
    paddingHorizontal: 22,
    paddingVertical: 14,
  },
  codeText: {
    fontSize: 32,
    fontWeight: "700",
    letterSpacing: 2,
  },
  primaryButton: {
    borderRadius: 12,
    paddingVertical: 14,
    paddingHorizontal: 18,
    alignItems: "center",
    justifyContent: "center",
  },
  primaryButtonText: {
    fontSize: 16,
    fontWeight: "600",
  },
  secondaryButton: {
    borderWidth: 1,
    borderRadius: 12,
    paddingVertical: 13,
    paddingHorizontal: 18,
    alignItems: "center",
    justifyContent: "center",
  },
  secondaryButtonText: {
    fontSize: 15,
    fontWeight: "600",
  },
  alert: {
    fontSize: 14,
    lineHeight: 20,
  },
});
