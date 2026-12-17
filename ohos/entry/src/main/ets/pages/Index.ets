import common from '@ohos.app.ability.common';
import preferences from '@ohos.data.preferences';
import hilog from '@ohos.hilog';
import window from '@ohos.window';
import pippin from 'libpippin_ohos.so';

const DOMAIN = 0x0001;
const TAG = 'Pippin';
const PREF_NAME = 'pippin_prefs';

interface StatusSnapshot {
  state: string;
  step: string;
  decoder: string;
  error: string;
  wrongPassword: boolean;
  canvasWidth: number;
  canvasHeight: number;
  surfaceWidth: number;
  surfaceHeight: number;
  renderScale: number;
  gpuBackend: string;
}

interface DemoResult {
  status: string;
  width?: number;
  height?: number;
  chromaWidth?: number;
  chromaHeight?: number;
  layout?: string;
  frames?: number;
  decodeFps1t?: number;
  decodeFps2t?: number;
  decodeFps4t?: number;
  renderFps?: number;
  gpuBackend?: string;
  error?: string;
}

@Entry
@Component
struct Index {
  @State host: string = '';
  @State portText: string = '5900';
  @State user: string = '';
  @State password: string = '';
  @State sessionMode: string = 'share';
  @State halfScale: boolean = false;
  @State autoResize: boolean = true;
  @State swapCtrlCmd: boolean = false;
  @State rememberTarget: boolean = true;

  @State status: StatusSnapshot = {
    state: 'idle',
    step: '',
    decoder: 'none',
    error: '',
    wrongPassword: false,
    canvasWidth: 0,
    canvasHeight: 0,
    surfaceWidth: 0,
    surfaceHeight: 0,
    renderScale: 1.0,
    gpuBackend: ''
  };
  @State toolbarExpanded: boolean = true;
  @State toolbarHovered: boolean = false;
  @State isFullscreen: boolean = false;
  @State decoderSelfTest: string = '';
  @State demoMode: boolean = false;
  @State demoText: string = '';

  private vpWidth: number = 1280;
  private vpHeight: number = 720;
  private pollTimer: number = -1;
  private prefStore: preferences.Preferences | null = null;

  aboutToAppear(): void {
    const density = AppStorage.get<number>('displayDensity') ?? 2.0;
    pippin.setDensity(density);

    this.decoderSelfTest = pippin.selfTestDecoder();
    hilog.info(DOMAIN, TAG, 'Decoder self-test: %{public}s', this.decoderSelfTest);

    this.loadPreferences();
    this.refreshStatus();
    this.pollTimer = setInterval(() => {
      this.refreshStatus();
    }, 200);

    const autoDemo = AppStorage.get<string>('autoDemo');
    if (autoDemo === '720p' || autoDemo === '1440p') {
      AppStorage.delete('autoDemo');
      setTimeout(() => {
        this.runDemo(autoDemo);
      }, 500);
    }
  }

  aboutToDisappear(): void {
    if (this.pollTimer !== -1) {
      clearInterval(this.pollTimer);
      this.pollTimer = -1;
    }
    pippin.disconnect();
  }

  private async loadPreferences(): Promise<void> {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const store = await preferences.getPreferences(ctx, PREF_NAME);
      this.prefStore = store;
      const savedHost = await store.get('host', '') as string;
      const savedUser = await store.get('user', '') as string;
      const savedPort = await store.get('port', '5900') as string;
      if (savedHost.length > 0) {
        this.host = savedHost;
      }
      if (savedUser.length > 0) {
        this.user = savedUser;
      }
      if (savedPort.length > 0) {
        this.portText = savedPort;
      }
    } catch (e) {
      hilog.warn(DOMAIN, TAG, 'Failed to read preferences: %{public}s', JSON.stringify(e));
    }
  }

  private async savePreferences(): Promise<void> {
    if (!this.prefStore) {
      return;
    }
    try {
      if (this.rememberTarget) {
        await this.prefStore.put('host', this.host.trim());
        await this.prefStore.put('user', this.user.trim());
        await this.prefStore.put('port', this.portText.trim() || '5900');
      } else {
        await this.prefStore.delete('host');
        await this.prefStore.delete('user');
        await this.prefStore.delete('port');
      }
      await this.prefStore.flush();
    } catch (e) {
      hilog.warn(DOMAIN, TAG, 'Failed to save preferences: %{public}s', JSON.stringify(e));
    }
  }

  private refreshStatus(): void {
    try {
      const raw = pippin.getStatus();
      const parsed = JSON.parse(raw) as StatusSnapshot;
      const prevState = this.status.state;
      this.status = parsed;
      if (prevState !== 'connected' && parsed.state === 'connected') {
        this.toolbarExpanded = false;
        this.focusSurface();
      }
    } catch (e) {
      hilog.warn(DOMAIN, TAG, 'Failed to parse status: %{public}s', JSON.stringify(e));
    }
    if (this.demoMode) {
      try {
        const rawDemo = pippin.getDemoResult();
        if (rawDemo.length > 0) {
          const d = JSON.parse(rawDemo) as DemoResult;
          if (d.status === 'running') {
            this.demoText = 'Decoding & rendering HEVC 4:4:4…';
          } else if (d.status === 'done') {
            this.demoText = `${d.width}×${d.height} (${d.layout} ${d.chromaWidth}×${d.chromaHeight}) · ${d.frames}f · 1T:${d.decodeFps1t} 2T:${d.decodeFps2t} 4T:${d.decodeFps4t} · Render:${d.renderFps}fps · ${d.gpuBackend}`;
          } else if (d.status === 'error') {
            this.demoText = `Demo error: ${d.error ?? 'unknown'}`;
          }
        }
      } catch (e) {
        hilog.warn(DOMAIN, TAG, 'Failed to parse demo result: %{public}s', JSON.stringify(e));
      }
    }
  }

  private async runDemo(variant: string): Promise<void> {
    this.demoMode = true;
    this.demoText = `Loading demo_444_${variant}.hevc…`;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const bytes = await ctx.resourceManager.getRawFileContent(`demo_444_${variant}.hevc`);
      const buf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
      const started = pippin.startHevcDemo(buf);
      if (!started) {
        this.demoText = 'Failed to start HEVC demo';
      }
    } catch (e) {
      this.demoText = `Demo load failed: ${JSON.stringify(e)}`;
      hilog.error(DOMAIN, TAG, 'runDemo failed: %{public}s', JSON.stringify(e));
    }
  }

  private stopDemo(): void {
    pippin.stopHevcDemo();
    this.demoMode = false;
    this.demoText = '';
  }

  private focusSurface(): void {
    try {
      this.getUIContext().getFocusController().requestFocus('pippin_surface');
    } catch (_e) {
      // Ignore if surface is not yet focusable.
    }
  }

  private startConnect(): void {
    const host = this.host.trim();
    const user = this.user.trim();
    const portNum = parseInt(this.portText.trim() || '5900', 10);
    const port = Number.isNaN(portNum) ? 5900 : Math.max(1, Math.min(65535, portNum));
    const scale = this.halfScale ? 0.5 : 1.0;
    const density = AppStorage.get<number>('displayDensity') ?? 2.0;

    if (host.length === 0 || user.length === 0 || this.password.length === 0) {
      this.status = {
        state: 'error',
        step: '',
        decoder: this.status.decoder,
        error: 'Please enter Host, User, and Password.',
        wrongPassword: false,
        canvasWidth: this.status.canvasWidth,
        canvasHeight: this.status.canvasHeight,
        surfaceWidth: this.status.surfaceWidth,
        surfaceHeight: this.status.surfaceHeight,
        renderScale: this.status.renderScale,
        gpuBackend: this.status.gpuBackend
      };
      return;
    }

    this.savePreferences();
    pippin.connect(
      host,
      user,
      this.password,
      port,
      this.sessionMode,
      scale,
      this.autoResize,
      this.swapCtrlCmd,
      density
    );
    this.refreshStatus();
  }

  private toggleFullscreen(): void {
    const win = AppStorage.get<window.Window>('mainWindow');
    if (!win) {
      return;
    }
    try {
      if (this.isFullscreen) {
        win.recover();
        this.isFullscreen = false;
      } else {
        win.maximize();
        this.isFullscreen = true;
      }
    } catch (e) {
      hilog.warn(DOMAIN, TAG, 'Fullscreen toggle failed: %{public}s', JSON.stringify(e));
    }
  }

  private handleMouse(event: MouseEvent): void {
    if (this.status.state !== 'connected' || this.vpWidth <= 0 || this.vpHeight <= 0) {
      return;
    }
    let action = 0;
    if (event.action === MouseAction.Press) {
      action = 1;
      this.focusSurface();
    } else if (event.action === MouseAction.Release) {
      action = 2;
    } else if (event.action === MouseAction.CANCEL) {
      action = 3;
    }
    let button = 0;
    if (event.button === MouseButton.Left) {
      button = 1;
    } else if (event.button === MouseButton.Right) {
      button = 2;
    } else if (event.button === MouseButton.Middle) {
      button = 4;
    }
    const nx = Math.max(0, Math.min(1, event.x / this.vpWidth));
    const ny = Math.max(0, Math.min(1, event.y / this.vpHeight));
    pippin.onPointer(action, button, nx, ny);
  }

  private handleAxis(event: AxisEvent): void {
    if (this.status.state !== 'connected' || this.vpWidth <= 0 || this.vpHeight <= 0) {
      return;
    }
    const delta = event.getVerticalAxisValue();
    if (delta === 0) {
      return;
    }
    const nx = Math.max(0, Math.min(1, event.x / this.vpWidth));
    const ny = Math.max(0, Math.min(1, event.y / this.vpHeight));
    // Positive delta scrolls down on ArkUI axis events; invert to match RFB scroll up > 0.
    pippin.onScroll(-delta / 15.0, nx, ny);
  }

  private getModifier(event: KeyEvent, name: string): boolean {
    try {
      return event.getModifierKeyState ? event.getModifierKeyState([name]) : false;
    } catch (_e) {
      return false;
    }
  }

  private handleTouch(event: TouchEvent): void {
    if (this.status.state !== 'connected' || this.vpWidth <= 0 || this.vpHeight <= 0) {
      return;
    }
    if (event.touches.length === 0) {
      return;
    }
    const t = event.touches[0];
    let action = 0;
    let button = 0;
    if (event.type === TouchType.Down) {
      action = 1;
      button = 1;
      this.focusSurface();
    } else if (event.type === TouchType.Up) {
      action = 2;
      button = 1;
    } else if (event.type === TouchType.Cancel) {
      action = 3;
    }
    const nx = Math.max(0, Math.min(1, t.x / this.vpWidth));
    const ny = Math.max(0, Math.min(1, t.y / this.vpHeight));
    pippin.onPointer(action, button, nx, ny);
  }

  private handleKey(event: KeyEvent): void {
    if (this.status.state !== 'connected') {
      return;
    }
    const pressed = event.type === KeyType.Down;
    const shift = this.getModifier(event, 'Shift');
    const ctrl = this.getModifier(event, 'Ctrl');
    const alt = this.getModifier(event, 'Alt');
    const meta = event.metaKey === 1;
    const unicode = event.unicode ?? 0;
    hilog.debug(DOMAIN, TAG, 'handleKey: code=%{public}d down=%{public}s unicode=%{public}d', event.keyCode, String(pressed), unicode);
    pippin.onKey(pressed, event.keyCode, shift, ctrl, alt, meta, unicode);
    event.stopPropagation();
  }

  @Builder
  ConnectDialog() {
    Column({ space: 14 }) {
      Row() {
        Column({ space: 2 }) {
          Text('pippin')
            .fontSize(24)
            .fontWeight(FontWeight.Bold)
            .fontColor('#F3F6FB')
          Text('macOS High-Performance Screen Sharing')
            .fontSize(12)
            .fontColor('#9AA4B2')
        }
        Blank()
        if (this.status.gpuBackend.length > 0) {
          Text(`${this.status.gpuBackend} · ${this.decoderSelfTest}`)
            .fontSize(11)
            .fontColor('#7D8898')
        }
      }
      .width('100%')

      Row({ space: 10 }) {
        Column({ space: 4 }) {
          Text('Mac Host / IPv4')
            .fontSize(12)
            .fontColor('#B8C2D0')
          TextInput({ placeholder: 'e.g. 192.168.1.50 or mac.local', text: this.host })
            .backgroundColor('#1A1F29')
            .fontColor('#F3F6FB')
            .placeholderColor('#5C6675')
            .borderRadius(8)
            .onChange((val: string) => { this.host = val; })
        }
        .layoutWeight(3)

        Column({ space: 4 }) {
          Text('Port')
            .fontSize(12)
            .fontColor('#B8C2D0')
          TextInput({ placeholder: '5900', text: this.portText })
            .type(InputType.Number)
            .backgroundColor('#1A1F29')
            .fontColor('#F3F6FB')
            .borderRadius(8)
            .onChange((val: string) => { this.portText = val; })
        }
        .layoutWeight(1)
      }
      .width('100%')

      Column({ space: 4 }) {
        Text('macOS Username')
          .fontSize(12)
          .fontColor('#B8C2D0')
        TextInput({ placeholder: 'alice', text: this.user })
          .backgroundColor('#1A1F29')
          .fontColor('#F3F6FB')
          .placeholderColor('#5C6675')
          .borderRadius(8)
          .onChange((val: string) => { this.user = val; })
      }
      .width('100%')

      Column({ space: 4 }) {
        Text('Password')
          .fontSize(12)
          .fontColor('#B8C2D0')
        TextInput({ placeholder: 'Account password', text: this.password })
          .type(InputType.Password)
          .backgroundColor('#1A1F29')
          .fontColor('#F3F6FB')
          .placeholderColor('#5C6675')
          .borderRadius(8)
          .onChange((val: string) => { this.password = val; })
          .onSubmit(() => { this.startConnect(); })
      }
      .width('100%')

      Row({ space: 12 }) {
        Button(this.sessionMode === 'share' ? 'Share Screen' : 'Separate Session')
          .height(32)
          .fontSize(12)
          .backgroundColor('#232A38')
          .fontColor('#D7E0EE')
          .onClick(() => {
            this.sessionMode = this.sessionMode === 'share' ? 'alt' : 'share';
          })

        Button(this.halfScale ? '0.5× Scale' : '1.0× Scale')
          .height(32)
          .fontSize(12)
          .backgroundColor(this.halfScale ? '#284B7A' : '#232A38')
          .fontColor('#D7E0EE')
          .onClick(() => {
            this.halfScale = !this.halfScale;
          })

        Button(this.swapCtrlCmd ? 'Ctrl ↔ Cmd' : 'Super = Cmd')
          .height(32)
          .fontSize(12)
          .backgroundColor(this.swapCtrlCmd ? '#284B7A' : '#232A38')
          .fontColor('#D7E0EE')
          .onClick(() => {
            this.swapCtrlCmd = !this.swapCtrlCmd;
          })
      }
      .width('100%')

      Row({ space: 16 }) {
        Row({ space: 6 }) {
          Checkbox()
            .select(this.autoResize)
            .onChange((val: boolean) => { this.autoResize = val; })
          Text('Auto-resize display')
            .fontSize(12)
            .fontColor('#B8C2D0')
        }
        Row({ space: 6 }) {
          Checkbox()
            .select(this.rememberTarget)
            .onChange((val: boolean) => { this.rememberTarget = val; })
          Text('Remember host & user')
            .fontSize(12)
            .fontColor('#B8C2D0')
        }
      }
      .width('100%')

      if (this.status.error.length > 0) {
        Text(this.status.error)
          .fontSize(12)
          .fontColor('#FF7B7B')
          .width('100%')
      }

      Button('Connect')
        .width('100%')
        .height(40)
        .fontSize(15)
        .fontWeight(FontWeight.Medium)
        .backgroundColor('#3A7AFE')
        .fontColor('#FFFFFF')
        .borderRadius(8)
        .onClick(() => { this.startConnect(); })

      Row({ space: 10 }) {
        Button('Demo 720p 4:4:4')
          .layoutWeight(1)
          .height(32)
          .fontSize(12)
          .backgroundColor('#1E2634')
          .fontColor('#B8C2D0')
          .onClick(() => { this.runDemo('720p'); })
        Button('Demo 1440p 4:4:4')
          .layoutWeight(1)
          .height(32)
          .fontSize(12)
          .backgroundColor('#1E2634')
          .fontColor('#B8C2D0')
          .onClick(() => { this.runDemo('1440p'); })
      }
      .width('100%')
    }
    .width(440)
    .padding(24)
    .backgroundColor('#131720')
    .borderRadius(14)
    .border({ width: 1, color: '#273042' })
    .shadow({ radius: 24, color: '#80000000', offsetY: 8 })
  }

  @Builder
  SessionToolbar() {
    Column() {
      if (this.toolbarExpanded || this.toolbarHovered || this.status.state !== 'connected') {
        Row({ space: 8 }) {
          Row()
            .width(8)
            .height(8)
            .borderRadius(4)
            .backgroundColor(this.status.state === 'connected' ? '#38D399' : '#F59E0B')

          Text(
            this.status.state === 'connected'
              ? `${this.status.canvasWidth}×${this.status.canvasHeight} · ${this.status.decoder} · ${this.status.gpuBackend}`
              : (this.status.step.length > 0 ? `${this.status.step}…` : 'Connecting…')
          )
            .fontSize(12)
            .fontColor('#E5ECF6')

          Button(this.status.renderScale === 0.5 ? '½ On' : '½')
            .height(26)
            .fontSize(12)
            .backgroundColor(this.status.renderScale === 0.5 ? '#2B5B9E' : '#262E3D')
            .fontColor('#F3F6FB')
            .onClick(() => {
              const next = this.status.renderScale === 0.5 ? 1.0 : 0.5;
              pippin.setRenderScale(next);
              this.refreshStatus();
            })

          Button(this.isFullscreen ? 'Window' : 'Full')
            .height(26)
            .fontSize(12)
            .backgroundColor('#262E3D')
            .fontColor('#F3F6FB')
            .onClick(() => { this.toggleFullscreen(); })

          Button('Restart')
            .height(26)
            .fontSize(12)
            .backgroundColor('#262E3D')
            .fontColor('#F3F6FB')
            .onClick(() => { pippin.restart(); })

          Button('Disconnect')
            .height(26)
            .fontSize(12)
            .backgroundColor('#5B252C')
            .fontColor('#FFD9DC')
            .onClick(() => { pippin.disconnect(); })
        }
        .padding({ left: 12, right: 12, top: 6, bottom: 6 })
        .backgroundColor('#CC141923')
        .borderRadius(10)
        .border({ width: 1, color: '#333E52' })
      } else {
        Row()
          .width(56)
          .height(8)
          .backgroundColor('#8094A3B8')
          .borderRadius(4)
          .margin({ top: 4 })
          .onClick(() => { this.toolbarExpanded = true; })
      }
    }
    .padding({ top: 6 })
    .onHover((isHover: boolean) => {
      this.toolbarHovered = isHover;
      if (isHover) {
        this.toolbarExpanded = true;
      } else if (this.status.state === 'connected') {
        this.toolbarExpanded = false;
      }
    })
  }

  build() {
    Stack({ alignContent: Alignment.Top }) {
      Column() {
        XComponent({
          id: 'pippin_surface',
          type: XComponentType.SURFACE,
          libraryname: 'pippin_ohos'
        })
          .id('pippin_surface')
          .width('100%')
          .height('100%')
          .focusable(true)
          .defaultFocus(true)
          .hitTestBehavior(HitTestMode.None)
      }
        .width('100%')
        .height('100%')
        .onAreaChange((_oldArea: Area, newArea: Area) => {
          this.vpWidth = Number(newArea.width);
          this.vpHeight = Number(newArea.height);
        })
        .onMouse((event: MouseEvent) => {
          this.handleMouse(event);
        })
        .onTouch((event: TouchEvent) => {
          this.handleTouch(event);
        })
        .onAxisEvent((event: AxisEvent) => {
          this.handleAxis(event);
        })
        .onBlur(() => {
          pippin.onBlur();
        })

      if (this.demoMode) {
        Row({ space: 10 }) {
          Text(this.demoText)
            .fontSize(12)
            .fontColor('#E5ECF6')
          Button('Back')
            .height(26)
            .fontSize(12)
            .backgroundColor('#5B252C')
            .fontColor('#FFD9DC')
            .onClick(() => { this.stopDemo(); })
        }
        .padding({ left: 12, right: 12, top: 6, bottom: 6 })
        .margin({ top: 8 })
        .backgroundColor('#CC141923')
        .borderRadius(10)
        .border({ width: 1, color: '#333E52' })
      } else if (this.status.state === 'idle' || this.status.state === 'error') {
        Column() {
          this.ConnectDialog()
        }
        .width('100%')
        .height('100%')
        .justifyContent(FlexAlign.Center)
        .alignItems(HorizontalAlign.Center)
        .backgroundColor('#B30D1016')
      } else {
        this.SessionToolbar()
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#0D1016')
    .onKeyEvent((event: KeyEvent) => {
      this.handleKey(event);
    })
  }
}
