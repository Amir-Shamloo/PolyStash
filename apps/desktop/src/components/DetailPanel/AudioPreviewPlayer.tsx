import { useState, useCallback, type CSSProperties, type SyntheticEvent } from 'react';
import clsx from 'clsx';
import { convertFileSrc } from '@tauri-apps/api/core';
import { IconVideo } from '../Icons';
import styles from './AudioPreviewPlayer.module.css';

export interface AudioPreviewPlayerProps {
  filePath: string;
  className?: string;
  autoPlay?: boolean;
  isFullscreen?: boolean;
  onToggleFullscreen?: () => void;
  coverUrl?: string | null;
}

function IconMaximize({ size = 13 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3" />
    </svg>
  );
}

function IconMinimize({ size = 13 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d="M4 14h6m0 0v6m0-6L3 21m17-7h-6m0 0v6m0-6l7 7M14 10V4m0 6h6m-6 0l7-7M10 10V4m0 6H4m6 0L3 3" />
    </svg>
  );
}

function resolveAudioErrorMessage(mediaError: MediaError | null): string {
  if (mediaError?.code === 4) {
    return 'This audio format is not supported for in-app playback.';
  }
  return 'Unable to play audio format.';
}

function AudioToolbar({
  isFullscreen,
  onToggleFullscreen,
}: {
  isFullscreen: boolean;
  onToggleFullscreen: () => void;
}) {
  return (
    <div className={styles.audioToolbar} role="toolbar" aria-label="Audio Controls">
      <button
        type="button"
        className={styles.toolbarBtn}
        onClick={onToggleFullscreen}
        aria-label={isFullscreen ? 'Exit fullscreen' : 'Enter fullscreen'}
        title={isFullscreen ? 'Exit fullscreen' : 'Fullscreen'}
      >
        {isFullscreen ? <IconMinimize size={13} /> : <IconMaximize size={13} />}
      </button>
    </div>
  );
}

function AudioErrorOverlay({ message }: { message: string }) {
  return (
    <div className={styles.errorOverlay} role="alert">
      <IconVideo size={28} style={{ color: 'var(--color-brand-500)' }} />
      <span className={styles.errorTitle}>Playback Error</span>
      <span className={styles.errorMessage}>{message}</span>
      <span className={styles.errorHint}>Codec support required</span>
    </div>
  );
}

/**
 * In-app audio preview player with optional cover/waveform background and error overlay.
 */
export function AudioPreviewPlayer({
  filePath,
  className,
  autoPlay = false,
  isFullscreen = false,
  onToggleFullscreen,
  coverUrl,
}: AudioPreviewPlayerProps) {
  const [errorState, setErrorState] = useState<{ path: string; message: string } | null>(null);
  const playbackError = errorState?.path === filePath ? errorState.message : null;

  const handleError = useCallback(
    (e: SyntheticEvent<HTMLAudioElement, Event>) => {
      setErrorState({
        path: filePath,
        message: resolveAudioErrorMessage(e.currentTarget.error),
      });
    },
    [filePath]
  );

  const containerStyle: CSSProperties | undefined = coverUrl
    ? { backgroundImage: `url(${JSON.stringify(coverUrl)})` }
    : undefined;

  return (
    <div
      className={clsx(styles.audioContainer, coverUrl && styles.hasCover, className)}
      style={containerStyle}
    >
      {onToggleFullscreen && (
        <AudioToolbar isFullscreen={isFullscreen} onToggleFullscreen={onToggleFullscreen} />
      )}

      <audio
        src={convertFileSrc(filePath)}
        controls
        autoPlay={autoPlay}
        onError={handleError}
        className={styles.audioElement}
      />

      {playbackError && <AudioErrorOverlay message={playbackError} />}
    </div>
  );
}
