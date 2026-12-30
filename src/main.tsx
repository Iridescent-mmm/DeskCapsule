import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { RecoveryModal } from './components/RecoveryModal';
import { preloadInitialPayload, syncHitRegions } from './services/tauriBridge';
import './styles/deskcapsule.css';

// Fire initial Rust IPC immediately before React mounts for faster cold-boot first paint
void preloadInitialPayload().catch(() => {});

interface ErrorBoundaryState {
  hasError: boolean;
  retryCount: number;
  errorMessage: string;
}

class AppErrorBoundary extends React.Component<
  { children: React.ReactNode },
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = { hasError: false, retryCount: 0, errorMessage: '' };
  private timer: number | null = null;

  static getDerivedStateFromError(error: unknown): Partial<ErrorBoundaryState> {
    return {
      hasError: true,
      errorMessage: error instanceof Error ? error.message : String(error ?? '未知错误'),
    };
  }

  componentDidCatch(): void {
    // Ensure full-window input so recovery buttons are always clickable even from pass-through mode
    void syncHitRegions([], true).catch(() => {});
    if (this.state.retryCount < 3 && this.timer === null) {
      this.timer = window.setTimeout(() => {
        this.timer = null;
        this.setState((prev) => ({ hasError: false, retryCount: prev.retryCount + 1 }));
      }, 450);
    }
  }

  componentWillUnmount(): void {
    if (this.timer !== null) {
      window.clearTimeout(this.timer);
      this.timer = null;
    }
  }

  render() {
    if (this.state.hasError) {
      if (this.state.retryCount < 3) {
        return null;
      }
      return (
        <RecoveryModal
          title="DeskCapsule 界面恢复模式"
          description={`界面渲染出现异常（${this.state.errorMessage}）。您的收纳文件和桌面数据均未受影响，可尝试以下恢复操作：`}
          listenExitEvent
        />
      );
    }
    return <React.Fragment key={this.state.retryCount}>{this.props.children}</React.Fragment>;
  }
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <AppErrorBoundary>
      <App />
    </AppErrorBoundary>
  </React.StrictMode>
);
