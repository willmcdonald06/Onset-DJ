// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

// What the app asks of iOS beyond a window and sound.

#import "Shell.h"
#import <CoreAudioKit/CoreAudioKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

static NSString *const kFolders = @"folders";
/// How often folders that aren't there (a USB drive, say) are looked for.
static const int64_t kLookSeconds = 5;

/// The app's screen.
static UIViewController *root(void) {
    UIWindow *window = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if ([scene isKindOfClass:UIWindowScene.class]) {
            window = ((UIWindowScene *)scene).windows.firstObject;
        }
    }
    return window.rootViewController;
}

/// What a picker is shown over: the app's screen, if nothing is over it already.
static UIViewController *presenter(void) {
    UIViewController *over = root();
    if (over == nil || over.presentedViewController != nil) {
        return nil;
    }
    return over;
}

// MARK: - Folders

/// The folders the user picked, kept as bookmarks: iOS only lets the app into them
/// through one, and they survive a restart. Everything is done on `queue`, as a drive can
/// take its time.
@interface OnsetFolders : NSObject <UIDocumentPickerDelegate>
@end

@implementation OnsetFolders {
    dispatch_queue_t _queue;
    dispatch_source_t _timer;
    /// By bookmark, those that are open.
    NSMutableDictionary<NSData *, NSURL *> *_open;
    NSArray<NSString *> *_told;
}

+ (instancetype)shared {
    static OnsetFolders *shared;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        shared = [OnsetFolders new];
    });
    return shared;
}

- (instancetype)init {
    self = [super init];
    _queue = dispatch_queue_create("folders", DISPATCH_QUEUE_SERIAL);
    _open = [NSMutableDictionary new];
    _told = @[];
    _timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, _queue);
    dispatch_source_set_timer(_timer, DISPATCH_TIME_NOW, kLookSeconds * NSEC_PER_SEC,
                              NSEC_PER_SEC);
    __weak OnsetFolders *weak = self;
    dispatch_source_set_event_handler(_timer, ^{
        [weak look];
    });
    dispatch_resume(_timer);
    return self;
}

- (NSArray<NSData *> *)saved {
    return [NSUserDefaults.standardUserDefaults arrayForKey:kFolders] ?: @[];
}

- (void)save:(NSArray<NSData *> *)bookmarks {
    [NSUserDefaults.standardUserDefaults setObject:bookmarks forKey:kFolders];
}

- (void)close:(NSData *)bookmark {
    [_open[bookmark] stopAccessingSecurityScopedResource];
    [_open removeObjectForKey:bookmark];
}

/// Open the folders that have appeared, let go of those that are gone.
- (void)look {
    NSMutableArray<NSData *> *bookmarks = [self.saved mutableCopy];
    for (NSData *bookmark in _open.allKeys) {
        BOOL there = [NSFileManager.defaultManager fileExistsAtPath:_open[bookmark].path];
        if (!there || ![bookmarks containsObject:bookmark]) {
            [self close:bookmark];
        }
    }
    for (NSUInteger i = 0; i < bookmarks.count; i++) {
        NSData *bookmark = bookmarks[i];
        if (_open[bookmark] != nil) {
            continue;
        }
        BOOL stale = NO;
        NSURL *url = [NSURL URLByResolvingBookmarkData:bookmark
                                               options:0
                                         relativeToURL:nil
                                   bookmarkDataIsStale:&stale
                                                 error:nil];
        if (url == nil || ![url startAccessingSecurityScopedResource]) {
            continue;
        }
        if (stale) {
            NSData *fresh = [url bookmarkDataWithOptions:0
                          includingResourceValuesForKeys:nil
                                           relativeToURL:nil
                                                   error:nil];
            if (fresh != nil) {
                bookmark = fresh;
                bookmarks[i] = fresh;
                [self save:bookmarks];
            }
        }
        _open[bookmark] = url;
    }
    NSMutableArray<NSString *> *paths = [NSMutableArray new];
    for (NSData *bookmark in bookmarks) {
        NSString *path = _open[bookmark].path;
        if (path != nil && ![paths containsObject:path]) {
            [paths addObject:path];
        }
    }
    if ([paths isEqualToArray:_told]) {
        return;
    }
    _told = paths;
    const char **raw = calloc(paths.count + 1, sizeof(char *));
    if (raw == NULL) {
        return;
    }
    for (NSUInteger i = 0; i < paths.count; i++) {
        raw[i] = paths[i].fileSystemRepresentation;
    }
    onset_folders(raw, paths.count);
    free(raw);
}

- (void)pick {
    UIViewController *over = presenter();
    if (over == nil) {
        return;
    }
    UIDocumentPickerViewController *picker =
        [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[ UTTypeFolder ]];
    picker.delegate = self;
    [over presentViewController:picker animated:YES completion:nil];
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller
    didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    dispatch_async(_queue, ^{
        for (NSURL *url in urls) {
            // Making the bookmark needs access; `look` gets its own.
            BOOL access = [url startAccessingSecurityScopedResource];
            NSError *error = nil;
            NSData *bookmark = [url bookmarkDataWithOptions:0
                             includingResourceValuesForKeys:nil
                                              relativeToURL:nil
                                                      error:&error];
            if (bookmark != nil && ![self.saved containsObject:bookmark]) {
                [self save:[self.saved arrayByAddingObject:bookmark]];
            } else if (bookmark == nil) {
                NSLog(@"can't keep the folder: %@", error);
            }
            if (access) {
                [url stopAccessingSecurityScopedResource];
            }
        }
        [self look];
    });
}

- (BOOL)forgetLast {
    __block BOOL forgot = NO;
    dispatch_sync(_queue, ^{
        NSArray<NSData *> *saved = self.saved;
        if (saved.count > 0) {
            [self save:[saved subarrayWithRange:NSMakeRange(0, saved.count - 1)]];
            [self look];
            forgot = YES;
        }
    });
    return forgot;
}

@end

// MARK: - Bluetooth controllers

/// Apple's list of Bluetooth MIDI controllers nearby. One connected there is a MIDI port
/// like any other, which the app finds and connects to by itself. iOS keeps the
/// connection when the list closes.
@interface OnsetBluetooth : NSObject
@end

@implementation OnsetBluetooth

+ (void)show {
    UIViewController *over = presenter();
    if (over == nil) {
        return;
    }
    CABTMIDICentralViewController *list = [CABTMIDICentralViewController new];
    // The list has no way to close of its own.
    UIBarButtonItem *done =
        [[UIBarButtonItem alloc] initWithBarButtonSystemItem:UIBarButtonSystemItemDone
                                                      target:self
                                                      action:@selector(close)];
    list.navigationItem.rightBarButtonItem = done;
    list.title = @"Bluetooth controllers";
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:list];
    nav.modalPresentationStyle = UIModalPresentationFormSheet;
    [over presentViewController:nav animated:YES completion:nil];
}

+ (void)close {
    [root() dismissViewControllerAnimated:YES completion:nil];
}

@end

// MARK: - For Rust

void onset_connect_bluetooth(void) {
    [OnsetBluetooth show];
}

void onset_pick_folder(void) {
    [OnsetFolders.shared pick];
}

bool onset_forget_folder(void) {
    return [OnsetFolders.shared forgetLast];
}

/// Show a folder in the Files app. It only knows the app's own.
bool onset_show_folder(const char *path) {
    NSString *folder = [NSFileManager.defaultManager stringWithFileSystemRepresentation:path
                                                                                length:strlen(path)];
    NSString *documents = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory,
                                                              NSUserDomainMask, YES)
                              .firstObject.stringByResolvingSymlinksInPath;
    folder = folder.stringByResolvingSymlinksInPath;
    BOOL own = [folder isEqualToString:documents] ||
               [folder hasPrefix:[documents stringByAppendingString:@"/"]];
    if (!own) {
        return false;
    }
    NSURLComponents *url = [NSURLComponents new];
    url.scheme = @"shareddocuments";
    url.host = @"";
    url.path = folder;
    if (url.URL == nil) {
        return false;
    }
    [UIApplication.sharedApplication openURL:url.URL options:@{} completionHandler:nil];
    return true;
}

// MARK: -

void startShell(void) {
    (void)OnsetFolders.shared;
    [NSNotificationCenter.defaultCenter
        addObserverForName:UIKeyboardWillChangeFrameNotification
                    object:nil
                     queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *note) {
                    UIScreen *screen = note.object;
                    CGRect frame = [note.userInfo[UIKeyboardFrameEndUserInfoKey] CGRectValue];
                    CGFloat bottom = 0;
                    if ([screen isKindOfClass:UIScreen.class]) {
                        bottom = CGRectGetMaxY(screen.bounds);
                    }
                    // A floating keyboard isn't at the bottom, and covers nothing for long.
                    CGFloat height = MAX(0, bottom - CGRectGetMinY(frame));
                    if (CGRectGetMaxY(frame) < bottom - 1) {
                        height = 0;
                    }
                    onset_keyboard((float)height);
                }];
    [NSNotificationCenter.defaultCenter
        addObserverForName:UIKeyboardWillHideNotification
                    object:nil
                     queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *note) {
                    onset_keyboard(0);
                }];
}
