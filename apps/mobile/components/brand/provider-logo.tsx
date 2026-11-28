import { Text, StyleSheet } from "react-native";
import Svg, { Path, Polygon } from "react-native-svg";

export function normalizeProviderKey(
  provider: string | null | undefined,
): string {
  const raw = (provider ?? "").trim().toLowerCase();
  const compact = raw.replace(/[^a-z0-9]/g, "");
  if (!compact) return "unknown";
  if (compact.includes("openaicompatible") || compact === "local") {
    return "openai_compatible";
  }
  if (compact.includes("opencodego")) return "opencode_go";
  if (compact.includes("opencode")) return "opencode";
  if (compact.includes("openai")) return "openai";
  if (compact.includes("anthropic") || compact.includes("claude")) {
    return "anthropic";
  }
  if (compact.includes("openrouter")) return "openrouter";
  if (compact.includes("minimax")) return "minimax";
  if (compact === "xai" || compact.includes("grok")) return "xai";
  if (compact === "zai" || compact.includes("zai") || compact.includes("zhipu")) {
    return "zai";
  }
  if (compact === "exo" || compact.startsWith("exo")) return "exo";
  if (compact.includes("ollama")) return "ollama";
  if (compact.includes("lmstudio")) return "lm_studio";
  if (compact.includes("llamacpp") || compact.includes("llamaserver")) {
    return "llama_cpp";
  }
  if (compact === "vllm") return "vllm";
  return compact;
}

export function hasProviderLogoSvg(providerId: string): boolean {
  switch (normalizeProviderKey(providerId)) {
    case "openai":
    case "anthropic":
    case "xai":
    case "minimax":
    case "openrouter":
    case "opencode":
    case "opencode_go":
    case "exo":
    case "zai":
      return true;
    default:
      return false;
  }
}

export function providerInitials(label: string): string {
  const words = label.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return "?";
  if (words.length === 1) return words[0].slice(0, 2).toUpperCase();
  return words
    .slice(0, 2)
    .map((word) => word[0])
    .join("")
    .toUpperCase();
}

export interface ProviderLogoProps {
  providerId: string;
  label: string;
  color: string;
  size?: number;
}

export function ProviderLogo({
  providerId,
  label,
  color,
  size = 22,
}: ProviderLogoProps) {
  switch (normalizeProviderKey(providerId)) {
    case "openai":
      return (
        <Svg width={size} height={size} viewBox="0 0 20 20">
          <Path
            fill={color}
            d="M11.248 18.25q-.825 0-1.568-.314a4.3 4.3 0 0 1-1.32-.874 4 4 0 0 1-1.304.214 4 4 0 0 1-2.046-.544 4.27 4.27 0 0 1-1.518-1.485 4 4 0 0 1-.56-2.095q0-.48.131-1.04A4.4 4.4 0 0 1 2.04 10.71a4.07 4.07 0 0 1 .017-3.4 4.2 4.2 0 0 1 1.056-1.418 3.8 3.8 0 0 1 1.6-.842 3.9 3.9 0 0 1 .76-1.683q.593-.759 1.451-1.188a4.04 4.04 0 0 1 1.832-.429q.825 0 1.567.313.742.314 1.32.875a4 4 0 0 1 1.304-.215q1.106 0 2.046.545a4.14 4.14 0 0 1 1.501 1.485q.578.941.578 2.095 0 .48-.132 1.04.66.61 1.023 1.419.363.792.363 1.666 0 .892-.38 1.717a4.3 4.3 0 0 1-1.072 1.435 3.8 3.8 0 0 1-1.584.825 3.8 3.8 0 0 1-.775 1.683 4.06 4.06 0 0 1-1.436 1.188 4.04 4.04 0 0 1-1.832.429m-4.076-2.062q.825 0 1.435-.347l3.103-1.782a.36.36 0 0 0 .164-.313v-1.42L7.881 14.62a.67.67 0 0 1-.726 0l-3.118-1.798a.5.5 0 0 1-.017.115v.198q0 .841.396 1.551.413.693 1.139 1.089a3.2 3.2 0 0 0 1.617.412m.165-2.69a.4.4 0 0 0 .181.05q.083 0 .165-.05l1.238-.71-3.977-2.31a.7.7 0 0 1-.363-.643v-3.58q-.825.362-1.32 1.122a2.9 2.9 0 0 0-.495 1.65q0 .809.413 1.55.412.743 1.072 1.123zm3.91 3.663q.875 0 1.585-.396a2.96 2.96 0 0 0 1.534-2.64v-3.564a.32.32 0 0 0-.165-.297l-1.254-.726v4.604a.7.7 0 0 1-.363.643l-3.119 1.799a3 3 0 0 0 1.783.577m.627-6.039V8.878L10.01 7.822 8.129 8.878v2.244l1.881 1.056zM7.057 5.859a.7.7 0 0 1 .363-.644l3.119-1.798a3 3 0 0 0-1.782-.578q-.874 0-1.584.396A2.96 2.96 0 0 0 6.05 4.324a3.07 3.07 0 0 0-.396 1.551v3.547q0 .199.165.314l1.237.726zm8.383 7.887q.825-.364 1.303-1.123.495-.758.495-1.65a3.15 3.15 0 0 0-.412-1.55q-.413-.743-1.073-1.123l-3.086-1.782q-.099-.065-.181-.049a.3.3 0 0 0-.165.05l-1.238.692 3.993 2.327a.6.6 0 0 1 .264.264.64.64 0 0 1 .1.363zm-3.317-8.382a.63.63 0 0 1 .726 0l3.135 1.831v-.297q0-.792-.396-1.501a2.86 2.86 0 0 0-1.105-1.155q-.71-.43-1.65-.43-.825 0-1.436.347L8.294 5.941a.36.36 0 0 0-.165.314v1.418z"
          />
        </Svg>
      );
    case "anthropic":
      return (
        <Svg width={size} height={size} viewBox="0 0 24 24">
          <Path
            fill={color}
            d="M17.3041 3.541h-3.6718l6.696 16.918H24Zm-10.6082 0L0 20.459h3.7442l1.3693-3.5527h7.0052l1.3693 3.5528h3.7442L10.5363 3.5409Zm-.3712 10.2232 2.2914-5.9456 2.2914 5.9456Z"
          />
        </Svg>
      );
    case "xai":
      return (
        <Svg width={size} height={size} viewBox="0 0 466.04 516.93">
          <Polygon
            fill={color}
            points="0.12 182.71 234.14 516.92 338.15 516.92 104.13 182.71 0.12 182.71"
          />
          <Polygon
            fill={color}
            points="0 516.92 104.08 516.92 156.08 442.67 104.04 368.34 0 516.92"
          />
          <Polygon
            fill={color}
            points="466.04 0 361.96 0 182.1 256.86 234.15 331.18 466.04 0"
          />
          <Polygon
            fill={color}
            points="380.78 516.92 466.04 516.92 466.04 37.16 380.78 158.92 380.78 516.92"
          />
        </Svg>
      );
    case "minimax":
      return (
        <Svg width={size} height={size} viewBox="0 0 24 24">
          <Path
            fill={color}
            d="M11.43 3.92a.86.86 0 1 0-1.718 0v14.236a1.999 1.999 0 0 1-3.997 0V9.022a.86.86 0 1 0-1.718 0v3.87a1.999 1.999 0 0 1-3.997 0V11.49a.57.57 0 0 1 1.139 0v1.404a.86.86 0 0 0 1.719 0V9.022a1.999 1.999 0 0 1 3.997 0v9.134a.86.86 0 0 0 1.719 0V3.92a1.998 1.998 0 1 1 3.996 0v11.788a.57.57 0 1 1-1.139 0zm10.572 3.105a2 2 0 0 0-1.999 1.997v7.63a.86.86 0 0 1-1.718 0V3.923a1.999 1.999 0 0 0-3.997 0v16.16a.86.86 0 0 1-1.719 0V18.08a.57.57 0 1 0-1.138 0v2a1.998 1.998 0 0 0 3.996 0V3.92a.86.86 0 0 1 1.719 0v12.73a1.999 1.999 0 0 0 3.996 0V9.023a.86.86 0 1 1 1.72 0v6.686a.57.57 0 0 0 1.138 0V9.022a2 2 0 0 0-1.998-1.997"
          />
        </Svg>
      );
    case "openrouter":
      return (
        <Svg
          width={Math.round(size * 1.05)}
          height={Math.round(size * 0.75)}
          viewBox="0 0 1024 730"
        >
          <Path
            fill={color}
            fillRule="evenodd"
            d="M795.893 0C915.776 0 1012.95 97.9963 1012.95 218.88C1012.95 339.764 915.776 437.76 795.893 437.76L1011.2 654.869C1038.55 682.447 1019.18 729.6 980.504 729.6H361.77C161.97 729.6 0 566.273 0 364.8C0 163.327 161.97 0 361.77 0L795.893 0ZM361.77 145.92C241.89 145.92 144.708 243.916 144.708 364.8C144.708 485.684 241.89 583.68 361.77 583.68C481.649 583.68 578.831 485.684 578.831 364.8C578.831 243.916 481.649 145.92 361.77 145.92Z"
          />
        </Svg>
      );
    case "opencode":
      return (
        <Svg
          width={Math.round(size * 0.8)}
          height={size}
          viewBox="0 0 24 30"
        >
          <Path fill={color} fillOpacity={0.4} d="M18 24H6V12H18V24Z" />
          <Path
            fill={color}
            fillRule="evenodd"
            d="M18 6H6V24H18V6ZM24 30H0V0H24V30Z"
          />
        </Svg>
      );
    case "opencode_go":
      return (
        <Svg
          width={Math.round(size * 1.12)}
          height={Math.round(size * 0.88)}
          viewBox="0 0 38 30"
        >
          <Path fill={color} fillOpacity={0.4} d="M18 24H6V12H18V24Z" />
          <Path
            fill={color}
            fillRule="evenodd"
            d="M18 6H6V24H18V6ZM24 30H0V0H24V30Z"
          />
          <Path
            fill={color}
            d="M28 9H33L38 15L33 21H28L33 15L28 9Z"
          />
        </Svg>
      );
    case "exo":
      return (
        <Svg
          width={Math.round(size * 1.4)}
          height={Math.round(size * 0.35)}
          viewBox="0 0 20 5"
        >
          <Path
            fill={color}
            fillRule="evenodd"
            d="M1 0H5V1H6V3H2V4H6V5H1V4H0V1H1ZM2 1V2H4V1Z"
          />
          <Path
            fill={color}
            d="M7 0H9V1H11V0H13V1H12V2H11V3H12V4H13V5H11V4H9V5H7V4H8V3H9V2H8V1H7Z"
          />
          <Path
            fill={color}
            fillRule="evenodd"
            d="M15 0H19V1H20V4H19V5H15V4H14V1H15ZM16 1V4H18V1Z"
          />
        </Svg>
      );
    case "zai":
      return (
        <Svg width={size} height={Math.round(size * 0.82)} viewBox="0 0 56 46">
          <Path
            fill={color}
            d="M29.4256 0.436371L24.2163 7.04244H3.52728L8.73286 0.436371H29.4256Z"
          />
          <Path
            fill={color}
            d="M52.2648 38.5712L47.0592 45.1739H26.4422L31.644 38.5712H52.2648Z"
          />
          <Path
            fill={color}
            d="M55.9614 0.436371L20.7049 45.1742H0.0390625L5.24089 38.5715L16.7845 24.1041L30.0903 7.04244L35.2955 0.436371H55.9614Z"
          />
        </Svg>
      );
    default:
      return (
        <Text style={[styles.providerInitials, { color }]}>
          {providerInitials(label)}
        </Text>
      );
  }
}

const styles = StyleSheet.create({
  providerInitials: {
    fontSize: 12,
    fontWeight: "700",
    letterSpacing: 0.4,
  },
});
