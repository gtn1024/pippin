import AbilityConstant from '@ohos.app.ability.AbilityConstant';
import UIAbility from '@ohos.app.ability.UIAbility';
import Want from '@ohos.app.ability.Want';
import display from '@ohos.display';
import hilog from '@ohos.hilog';
import window from '@ohos.window';

const DOMAIN = 0x0001;
const TAG = 'Pippin';

export default class EntryAbility extends UIAbility {
  onCreate(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(DOMAIN, TAG, '%{public}s', 'EntryAbility onCreate');
    this.captureAutoDemo(want);
    try {
      const def = display.getDefaultDisplaySync();
      AppStorage.setOrCreate('displayDensity', def.densityPixels || 2.0);
    } catch (e) {
      AppStorage.setOrCreate('displayDensity', 2.0);
    }
  }

  onNewWant(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.captureAutoDemo(want);
  }

  private captureAutoDemo(want: Want): void {
    if (want.parameters) {
      const demoParam = want.parameters['demo'];
      if (typeof demoParam === 'string' && (demoParam === '720p' || demoParam === '1440p')) {
        AppStorage.setOrCreate('autoDemo', demoParam);
      }
    }
  }

  onDestroy(): void {
    hilog.info(DOMAIN, TAG, '%{public}s', 'EntryAbility onDestroy');
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    hilog.info(DOMAIN, TAG, '%{public}s', 'EntryAbility onWindowStageCreate');
    try {
      const mainWin = windowStage.getMainWindowSync();
      AppStorage.setOrCreate('mainWindow', mainWin);
    } catch (e) {
      hilog.warn(DOMAIN, TAG, 'getMainWindowSync failed: %{public}s', JSON.stringify(e));
    }

    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(DOMAIN, TAG, 'Failed to load Index: %{public}s', JSON.stringify(err));
        return;
      }
      hilog.info(DOMAIN, TAG, '%{public}s', 'Succeeded in loading pages/Index');
    });
  }

  onWindowStageDestroy(): void {
    AppStorage.delete('mainWindow');
    hilog.info(DOMAIN, TAG, '%{public}s', 'EntryAbility onWindowStageDestroy');
  }
}
