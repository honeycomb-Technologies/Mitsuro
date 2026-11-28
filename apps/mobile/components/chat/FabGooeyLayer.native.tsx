import { useEffect, useState, type ComponentType } from 'react';

import {
  FAB_GOOEY_ENABLED,
  type GooeyOrientation,
  type GooeyProgresses,
} from './fabGooey';

type LayerProps = {
  progresses: GooeyProgresses;
  pillCount: number;
  fill: string;
  orientation?: GooeyOrientation;
};

let cachedImpl: ComponentType<LayerProps> | null = null;
let preloadPromise: Promise<ComponentType<LayerProps> | null> | null = null;

function loadGooeyCore(): Promise<ComponentType<LayerProps> | null> {
  if (cachedImpl) return Promise.resolve(cachedImpl);
  if (!preloadPromise) {
    preloadPromise = import('./FabGooeyLayerCore')
      .then((mod) => {
        cachedImpl = mod.FabGooeyLayer;
        return cachedImpl;
      })
      .catch(() => null);
  }
  return preloadPromise;
}

if (FAB_GOOEY_ENABLED) {
  void loadGooeyCore();
}

export function FabGooeyLayer(props: LayerProps) {
  const [Impl, setImpl] = useState<ComponentType<LayerProps> | null>(() => cachedImpl);

  useEffect(() => {
    if (!FAB_GOOEY_ENABLED || Impl) return;
    let cancelled = false;
    void loadGooeyCore().then((resolved) => {
      if (!cancelled && resolved) setImpl(() => resolved);
    });
    return () => {
      cancelled = true;
    };
  }, [Impl]);

  if (!FAB_GOOEY_ENABLED || !Impl) return null;
  return <Impl {...props} />;
}
