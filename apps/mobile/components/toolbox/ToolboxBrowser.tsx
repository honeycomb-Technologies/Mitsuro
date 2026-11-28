import { AtlasMobileSurface } from './AtlasMobileSurface';

interface ToolboxBrowserProps {
  visible: boolean;
}

export function ToolboxBrowser({ visible }: ToolboxBrowserProps) {
  return <AtlasMobileSurface visible={visible} />;
}
