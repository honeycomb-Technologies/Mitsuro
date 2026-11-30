import { useState } from 'react';
import {
  View,
  Text,
  StyleSheet,
  Platform,
} from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';
import { QrCode } from 'lucide-react-native';
import * as Haptics from '../platform/haptics';
import { useThemeContext } from '../hooks/useTheme';
import { useConnection } from '../hooks/useConnection';
import { MitsuroWordmark } from '../components/brand';
import { FocusDrawer, PillButton, TonalField } from '../components/ui/primitives';
import { router } from 'expo-router';

function inferInitialServerUrl(): string {
  if (Platform.OS !== 'web' || typeof window === 'undefined') return '';

  const { origin, hostname, port } = window.location;
  if (!origin || origin === 'null') return '';

  const isExpoDevServer =
    (hostname === 'localhost' || hostname === '127.0.0.1') && port === '5173';
  if (isExpoDevServer) return '';

  return origin.replace(/\/+$/, '');
}

export default function OnboardingScreen() {
  const { theme } = useThemeContext();
  const { connect } = useConnection();
  const [serverUrl, setServerUrl] = useState(inferInitialServerUrl);
  const [token, setToken] = useState('');
  const [manualOpen, setManualOpen] = useState(false);
  const [isConnecting, setIsConnecting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleConnect = async () => {
    const url = (serverUrl.trim() || inferInitialServerUrl()).replace(/\/+$/, '');
    if (!url || !token.trim()) return;

    setIsConnecting(true);
    setError(null);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);

    const success = await connect(url, token.trim());

    if (success) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      setManualOpen(false);
      router.replace('/(tabs)');
    } else {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setError('Could not connect. Check your URL and token.');
    }

    setIsConnecting(false);
  };

  const t = theme.colors;
  const canConnect = Boolean((serverUrl.trim() || inferInitialServerUrl()) && token.trim());

  return (
    <SafeAreaView style={[styles.container, { backgroundColor: t.background }]}>
      <View style={styles.content}>
        <View style={styles.header}>
          <MitsuroWordmark width={200} color={t.foreground} />
          <Text style={[styles.subtitle, { color: t.mutedForeground }]}>
            Connect to your server
          </Text>
        </View>

        <View style={styles.actions}>
          <PillButton
            label="Pair with QR code"
            accessibilityLabel="Pair using a QR code"
            icon={<QrCode size={18} color={t.ctaForeground} strokeWidth={2} />}
            onPress={() => router.push('/pair')}
          />

          <PillButton
            label="Enter server details manually"
            variant="secondary"
            onPress={() => {
              setError(null);
              setManualOpen(true);
            }}
          />
        </View>

        <Text style={[styles.hint, { color: t.mutedForeground }]}>
          Open Settings → Connection in Mitsuro Desktop or run /pair in the TUI to show a QR code.
        </Text>
      </View>

      <FocusDrawer
        visible={manualOpen}
        title="Connect to server"
        subtitle="Enter your Mitsuro server URL and remote access token."
        onClose={() => setManualOpen(false)}
        footer={
          <PillButton
            label="Connect"
            accessibilityLabel="Connect to server"
            loading={isConnecting}
            disabled={!canConnect}
            onPress={() => void handleConnect()}
          />
        }
      >
        <TonalField
          label="Server URL"
          value={serverUrl}
          onChangeText={setServerUrl}
          placeholder="https://device.tail123.ts.net:8443"
          keyboardType="url"
          accessibilityLabel="Server URL"
        />
        <TonalField
          label="Access token"
          value={token}
          onChangeText={setToken}
          placeholder="mitsuro_remote_…"
          secureTextEntry
          accessibilityLabel="Remote access token"
        />
        {error ? (
          <Text style={[styles.error, { color: t.error }]}>{error}</Text>
        ) : null}
      </FocusDrawer>
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  content: {
    flex: 1,
    justifyContent: 'center',
    paddingHorizontal: 26,
    maxWidth: 440,
    width: '100%',
    alignSelf: 'center',
  },
  header: {
    alignItems: 'center',
    marginBottom: 48,
  },
  subtitle: {
    fontSize: 16,
    lineHeight: 22,
    marginTop: 14,
  },
  actions: {
    gap: 12,
  },
  error: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  hint: {
    fontSize: 13,
    lineHeight: 19,
    textAlign: 'center',
    marginTop: 28,
    paddingHorizontal: 8,
  },
});
