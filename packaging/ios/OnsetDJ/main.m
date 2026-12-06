// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

// Starts the app, which is all in Rust (crates/ios), and gives it a scene to be in: iOS
// wants one, and winit's window doesn't ask for it.

#import "Shell.h"

/// Put a window that has no scene into the app's.
static void attachToScene(UIWindow *window) {
    if (window == nil || window.windowScene != nil) {
        return;
    }
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if ([scene isKindOfClass:UIWindowScene.class]) {
            window.windowScene = (UIWindowScene *)scene;
            return;
        }
    }
}

/// Named in Info.plist.
@interface OnsetSceneDelegate : UIResponder <UIWindowSceneDelegate>
@end

@implementation OnsetSceneDelegate

- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)options {
    // A window that was shown before the scene connected.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    for (UIWindow *window in UIApplication.sharedApplication.windows) {
        attachToScene(window);
    }
#pragma clang diagnostic pop
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    // Nobody touches the screen for minutes while mixing on a controller.
    UIApplication.sharedApplication.idleTimerDisabled = YES;
}

@end

int main(int argc, char *argv[]) {
    @autoreleasepool {
        // Windows shown from now on.
        [NSNotificationCenter.defaultCenter
            addObserverForName:UIWindowDidBecomeVisibleNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *note) {
                        attachToScene(note.object);
                    }];
        startShell();
        onset_dj_main();
    }
    return 1;
}
