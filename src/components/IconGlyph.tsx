import React from 'react';
import type { AppEntry } from '../types';

const GLYPH_PATHS: Record<string, string> = {
  code: 'M8 6L3 12l5 6M16 6l5 6-5 6',
  term: 'M5 8l5 4-5 4M12 16h7',
  whale: 'M3 13h18c0 4-3.8 7-9 7s-9-3-9-7zM7 9.5h3M12 9.5h3',
  branch: 'M6 5v14M18 8v9M6 11h12',
  pen: 'M12 4l8 8-8 8-8-8 8-8zM12 9v6',
  bolt: 'M13 3L5 14h6l-1 7 9-11h-6l0-7z',
  db: 'M5 7c0-1.8 3.1-3 7-3s7 1.2 7 3v10c0 1.8-3.1 3-7 3s-7-1.2-7-3V7zM5 12c0 1.8 3.1 3 7 3s7-1.2 7-3',
  doc: 'M7 4h7l4 4v12H7V4zM10 12h6M10 16h6',
  globe: 'M12 4a8 8 0 100 16 8 8 0 000-16zM4.5 12h15M12 4c2.2 2.4 2.2 13.6 0 16',
  grid: 'M5 5h6v6H5zM13 5h6v6h-6zM5 13h6v6H5zM13 13h6v6h-6z',
  mail: 'M4 7h16v10H4V7zm0 0l8 6 8-6',
  music: 'M9 17V6l10-2v11M7 17a2 2 0 104 0 2 2 0 00-4 0zm10-2a2 2 0 104 0 2 2 0 00-4 0z',
  image: 'M4 6h16v12H4V6zm0 9l5-4 4 3 5-5 2 2',
  gear: 'M12 8.5a3.5 3.5 0 100 7 3.5 3.5 0 000-7zM12 4v2m0 12v2M4 12h2m12 0h2',
  folder: 'M4 7h6l2 2h8v9H4V7z',
  pc: 'M3 5h18v11H3V5zm6 11v3m6-3v3m-8 0h10',
  trash: 'M5 7h14M9 7V5h6v2m-8 0l1 12h8l1-12',
};

export const GLYPH_KEYS = Object.keys(GLYPH_PATHS);

export function getGlyphSvgString(glyph: string, size: number): string {
  const d = GLYPH_PATHS[glyph] ?? GLYPH_PATHS.folder;
  return `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="${d}"/></svg>`;
}

interface IconVisualProps {
  app: AppEntry;
  size: number;
  fill?: boolean;
  className?: string;
}

export const IconVisual: React.FC<IconVisualProps> = ({ app, size, fill, className }) => {
  if (app.iconDataUrl) {
    return (
      <img
        src={app.iconDataUrl}
        alt={app.name}
        draggable={false}
        loading="eager"
        decoding="async"
        className={className ? `app-icon-img ${className}` : 'app-icon-img'}
        style={{
          width: fill ? '100%' : size,
          height: fill ? '100%' : size,
          objectFit: 'contain',
          display: 'block',
          pointerEvents: 'none',
        }}
      />
    );
  }
  const d = GLYPH_PATHS[app.glyph] ?? GLYPH_PATHS.folder;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="#ffffff"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      style={{ pointerEvents: 'none' }}
    >
      <path d={d} />
    </svg>
  );
};
