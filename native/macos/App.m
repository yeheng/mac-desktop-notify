#import "../../src/appkit_toast.m"
#import "Native.h"
#import <ServiceManagement/ServiceManagement.h>
#import <UserNotifications/UserNotifications.h>

bool mdn_captured(void) {
    @autoreleasepool {
        SEL selector = NSSelectorFromString(@"isCaptured");
        for (NSScreen *screen in NSScreen.screens) {
            if ([screen respondsToSelector:selector]) {
                BOOL (*captured)(id, SEL) = (void *)[screen methodForSelector:selector];
                if (captured(screen, selector))
                    return true;
            }
        }
        return false;
    }
}
// Objective-C comparisons and logical operators yield int. Boxing them directly emits JSON 0/1.
static NSNumber *jsonBool(BOOL flag) { return flag ? @YES : @NO; }
static id value(id x) { return x == NSNull.null ? nil : x; }
static BOOL confirm(NSString *title, NSString *text, NSString *action, NSView *input) {
    NSAlert *alert = [NSAlert new];
    alert.messageText = title;
    alert.informativeText = text ?: @"";
    [alert addButtonWithTitle:action];
    [alert addButtonWithTitle:@"取消"];
    if (input)
        alert.accessoryView = input;
    [NSApp activateIgnoringOtherApps:YES];
    return [alert runModal] == NSAlertFirstButtonReturn;
}
static void trace(const char *event) {
    if (getenv("NC_TRACE") && strcmp(getenv("NC_TRACE"), "0"))
        fprintf(stderr, "NCTRACE\t%.0f\t%s\tprovider=appkit\n", NSDate.date.timeIntervalSince1970 * 1e9, event);
}

@interface MDNSettingsForm : NSView
@end
@implementation MDNSettingsForm
- (BOOL)isFlipped {
    return YES;
}
@end
@interface MDNApp : NSObject <NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate,
                              NSWindowDelegate, NSSearchFieldDelegate, UNUserNotificationCenterDelegate>
@property const void *context;
@property MDNPost post;
@property void *panel, *previewPanel;
@property(strong) NSSearchField *settingsSearch;
@property(strong) NSView *form;
@property(strong) NSTextField *empty;
@property(strong) NSArray<NSTextField *> *metrics;
@property(strong) NSMutableArray<NSColorWell *> *wells;
@property(strong) NSMutableDictionary *draft;
@property(strong) NSDictionary *profile;
@property BOOL island, hover, menu, hidden, modal;
@property(strong) NSTimer *captureTimer;
@property(strong) NSStatusItem *status;
@property(strong) NSDictionary *settings, *front, *tray;
@property(strong) NSArray *live, *history, *rows, *recent;
@property(strong) NSWindow *historyWindow, *settingsWindow, *workshop;
@property(strong) NSTableView *table;
@property(strong) NSSearchField *search;
@property(strong) NSPopUpButton *filter, *focus, *scripts, *groups;
@property(strong) NSTextView *detail, *editor;
@property(strong) NSTextField *dwell, *scriptName, *input;
@property(strong) NSButton *useIsland, *follow, *login, *remind, *muteButton;
@property(strong) NSStackView *actions;
@property BOOL undo, stackOnly, latest;
@property(strong) id keyboard;
@property NSInteger liveCount;
@property(strong) NSPopUpButton *position, *theme, *mirror, *sample;
@property(strong) NSButton *sound, *redact, *quiet;
@property(strong) NSTextField *start, *end, *width, *margin, *lines, *triggerWidth, *triggerHeight, *delay;
@property(copy) NSString *selection;
@end
static void clicked(const void *, int, const void *, size_t);
@implementation MDNApp
- (void)send:(NSDictionary *)event {
    if (!_post)
        return;
    NSData *data = [NSJSONSerialization dataWithJSONObject:event options:0 error:NULL];
    if (data)
        _post(_context, data.bytes, data.length);
}
- (void)applicationDidFinishLaunching:(NSNotification *)n {
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    self.status = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    self.status.button.image = [NSImage imageWithSystemSymbolName:@"bell" accessibilityDescription:@"通知中心"];
    self.status.button.imagePosition = NSImageLeft;
    [self updateTray:_tray ?: @{}];
    __block BOOL captured = mdn_captured();
    [self send:@{@"type" : @"capture", @"active" : jsonBool(captured)}];
    __weak MDNApp *weak = self;
    self.captureTimer =
        [NSTimer scheduledTimerWithTimeInterval:0.25
                                        repeats:YES
                                          block:^(__unused NSTimer *timer) {
                                              BOOL active = mdn_captured();
                                              if (active != captured) {
                                                  captured = active;
                                                  [weak send:@{@"type" : @"capture", @"active" : jsonBool(active)}];
                                              }
                                          }];
    self.keyboard = [NSEvent
        addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                     handler:^NSEvent *(NSEvent *event) {
                                         MDNApp *app = weak;
                                         if (app.settingsWindow.isKeyWindow &&
                                             (event.modifierFlags & NSEventModifierFlagCommand) &&
                                             [event.charactersIgnoringModifiers.lowercaseString isEqual:@"f"]) {
                                             [app.settingsWindow makeFirstResponder:app.settingsSearch];
                                             return nil;
                                         }
                                         if (!app.historyWindow.isKeyWindow)
                                             return event;
                                         NSString *key = event.charactersIgnoringModifiers.lowercaseString;
                                         BOOL cmd = (event.modifierFlags & NSEventModifierFlagCommand) != 0;
                                         if (cmd && ([key isEqual:@"f"] || [key isEqual:@"j"])) {
                                             if ([key isEqual:@"j"])
                                                 [app showHistory:0];
                                             [app.historyWindow makeFirstResponder:app.search];
                                             return nil;
                                         }
                                         if (event.keyCode == 53) {
                                             if (app.stackOnly)
                                                 [app.historyWindow close];
                                             else {
                                                 app.search.stringValue = @"";
                                                 [app.filter selectItemAtIndex:0];
                                                 [app.groups selectItemAtIndex:0];
                                                 [app filterChanged:nil];
                                                 [app.historyWindow makeFirstResponder:app.table];
                                             }
                                             return nil;
                                         }
                                         if (app.historyWindow.firstResponder == app.table) {
                                             if (event.keyCode == 36) {
                                                 [app openSelected];
                                                 return nil;
                                             }
                                             if (cmd && [key isEqual:@"z"]) {
                                                 [app send:@{@"type" : @"undo"}];
                                                 return nil;
                                             }
                                             if (event.keyCode == 51) {
                                                 [app deleteSelection];
                                                 return nil;
                                             }
                                         }
                                         return event;
                                     }];
    NSMenu *main = [NSMenu new];
    NSMenu *app = [NSMenu new];
    [app addItemWithTitle:@"退出通知中心" action:@selector(terminate:) keyEquivalent:@"q"];
    NSMenuItem *appMenu = [NSMenuItem new];
    [main addItem:appMenu];
    appMenu.submenu = app;
    NSMenu *edit = [[NSMenu alloc] initWithTitle:@"编辑"];
    for (NSArray *row in @[
             @[ @"撤销", @"undo:", @"z" ], @[ @"剪切", @"cut:", @"x" ], @[ @"复制", @"copy:", @"c" ],
             @[ @"粘贴", @"paste:", @"v" ], @[ @"全选", @"selectAll:", @"a" ],
             @[ @"关闭窗口", @"performClose:", @"w" ]
         ]) {
        [edit addItemWithTitle:row[0] action:NSSelectorFromString(row[1]) keyEquivalent:row[2]];
    }
    NSMenuItem *editMenu = [NSMenuItem new];
    [main addItem:editMenu];
    editMenu.submenu = edit;
    NSApp.mainMenu = main;
    if (NSBundle.mainBundle.bundleIdentifier)
        UNUserNotificationCenter.currentNotificationCenter.delegate = self;
}
- (void)application:(NSApplication *)app openURLs:(NSArray<NSURL *> *)urls {
    for (NSURL *url in urls)
        [self send:@{@"type" : @"url", @"url" : url.absoluteString}];
}
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)app {
    [app stop:nil];
    [app postEvent:[NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                      location:NSZeroPoint
                                 modifierFlags:0
                                     timestamp:0
                                  windowNumber:0
                                       context:nil
                                       subtype:0
                                         data1:0
                                         data2:0]
           atStart:NO];
    return NSTerminateCancel;
}
- (void)updateTray:(NSDictionary *)d {
    self.tray = d;
    NSInteger unread = [d[@"unread"] integerValue];
    _status.button.title = unread ? [NSString stringWithFormat:@" %ld", (long)unread] : @"";
    _status.button.image =
        [NSImage imageWithSystemSymbolName:[d[@"silenced"] boolValue] ? @"bell.slash" : @"bell"
                  accessibilityDescription:@"通知中心"];
    NSMenu *m = [NSMenu new];
    NSArray *labels = @[
        @"通知中心", [NSString stringWithFormat:@"待处理  %ld", (long)[d[@"pending"] integerValue]],
        [NSString stringWithFormat:@"进行中  %ld", (long)[d[@"running"] integerValue]], @"全部标为已读",
        [d[@"silenced"] boolValue] ? @"解除手动静默" : @"静默一小时", @"发送测试通知", @"设置…", @"脚本工作台…",
        @"退出"
    ];
    for (NSUInteger i = 0; i < labels.count; i++) {
        if (i == 3 || i == 6 || i == 8)
            [m addItem:NSMenuItem.separatorItem];
        NSMenuItem *item = [m addItemWithTitle:labels[i]
                                        action:@selector(menuItem:)
                                 keyEquivalent:i == 8 ? @"q" : @""];
        item.tag = i;
        item.target = self;
    }
    _status.menu = m;
}
- (void)menuItem:(NSMenuItem *)item {
    switch (item.tag) {
    case 0:
    case 1:
    case 2:
        [self showHistory:item.tag];
        break;
    case 3:
        [self send:@{@"type" : @"readAll"}];
        break;
    case 4:
        [self send:@{@"type" : @"silence"}];
        break;
    case 5:
        [self send:@{@"type" : @"test"}];
        break;
    case 6:
        [self showSettings];
        break;
    case 7:
        [self showWorkshop];
        break;
    case 8:
        [NSApp terminate:nil];
        break;
    }
}
- (void)dispatch:(NSDictionary *)d {
    NSString *type = d[@"type"];
    if ([type isEqual:@"tray"]) {
        [self updateTray:d];
    } else if ([type isEqual:@"settings"]) {
        self.settings = d[@"data"];
        NSDictionary *t = _settings[@"toast"];
        NSMutableDictionary *profile =
            [[t[@"profiles"] firstObject] mutableCopy] ?: [NSMutableDictionary dictionary];
        for (NSString *key in self.metricKeys)
            if (!value(profile[key]))
                [profile removeObjectForKey:key];
        self.profile = profile;
        BOOL island = [t[@"backend"] isEqual:@"island"];
        if (_panel && island != _island) {
            _hidden = NO;
            mdn_panel_destroy(_panel);
            _panel = NULL;
            _hover = _menu = NO;
            [self pause];
        }
        _island = island;
        if (!_panel)
            _panel = mdn_panel_create(clicked, (__bridge const void *)self, island);
        if (island)
            mdn_panel_watch(_panel, [_settings[@"follow"] boolValue], [t[@"islandTriggerWidth"] intValue],
                            [t[@"islandTriggerHeight"] intValue], [t[@"islandTriggerDelayMs"] intValue]);
        NSString *theme = _settings[@"theme"];
        NSApp.appearance = [theme isEqual:@"dark"]    ? [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua]
                           : [theme isEqual:@"light"] ? [NSAppearance appearanceNamed:NSAppearanceNameAqua]
                                                      : nil;
        [self loadSettings];
    } else if ([type isEqual:@"recent"]) {
        if (!_hover)
            return;
        self.recent = d[@"items"];
        if (_latest && !_recent.count) {
            _latest = _hover = NO;
            [self pause];
        }
        [self render:NO];
    } else if ([type isEqual:@"notifications"]) {
        self.live = d[@"items"];
        _liveCount = [d[@"count"] integerValue];
        NSDictionary *next = _live.firstObject;
        BOOL changed = ![_front[@"id"] isEqual:next[@"id"]];
        if (changed && next)
            [self endPreview];
        if (changed && (_front || next)) {
            _latest = NO;
            self.recent = nil;
            _hidden = NO;
            if (_hover || _menu) {
                _menu = _hover = NO;
                [self pause];
            }
        }
        self.front = next;
        [self render:changed];
        if (_stackOnly)
            [self reload];
    } else if ([type isEqual:@"history"]) {
        self.history = d[@"items"];
        _undo = [d[@"undo"] boolValue];
        [self reload];
    } else if ([type isEqual:@"window"]) {
        if ([d[@"name"] isEqual:@"settings"])
            [self showSettings];
        else if ([d[@"name"] isEqual:@"workshop"])
            [self showWorkshop];
        else
            [self showHistory:0];
    } else if ([type isEqual:@"sound"]) {
        [[NSSound soundNamed:d[@"name"]] play];
    } else if ([type isEqual:@"focus"]) {
        NSURL *url = [NSWorkspace.sharedWorkspace URLForApplicationWithBundleIdentifier:d[@"bundle"]];
        if (url)
            [NSWorkspace.sharedWorkspace openApplicationAtURL:url
                                                configuration:NSWorkspaceOpenConfiguration.configuration
                                            completionHandler:nil];
    } else if ([type isEqual:@"login"]) {
        if (@available(macOS 13, *)) {
            NSError *error = nil;
            if ([d[@"enabled"] boolValue])
                [SMAppService.mainAppService registerAndReturnError:&error];
            else
                [SMAppService.mainAppService unregisterAndReturnError:&error];
            if (error)
                NSLog(@"登录项 %@", error);
        }
    } else if ([type isEqual:@"openUrl"]) {
        NSURL *url = [NSURL URLWithString:d[@"url"]];
        if (url)
            [NSWorkspace.sharedWorkspace openURL:url];
    } else if ([type isEqual:@"mirror"] && NSBundle.mainBundle.bundleIdentifier) {
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert
                              completionHandler:^(BOOL allowed, __unused NSError *error) {
                                  if (!allowed)
                                      return;
                                  UNMutableNotificationContent *note = [UNMutableNotificationContent new];
                                  note.title = d[@"title"];
                                  note.body = d[@"body"];
                                  [center
                                      addNotificationRequest:[UNNotificationRequest
                                                                 requestWithIdentifier:NSUUID.UUID.UUIDString
                                                                               content:note
                                                                               trigger:nil]
                                       withCompletionHandler:^(NSError *err) {
                                           if (err)
                                               NSLog(@"系统通知 %@", err);
                                       }];
                              }];
    } else if ([type isEqual:@"scripts"]) {
        [_scripts removeAllItems];
        [_scripts addItemWithTitle:@"选择脚本…"];
        [_scripts addItemsWithTitles:d[@"names"]];
        [_scripts selectItemWithTitle:_scriptName.stringValue];
    } else if ([type isEqual:@"source"]) {
        _scriptName.stringValue = d[@"name"];
        _editor.string = d[@"text"];
    } else if ([type isEqual:@"saveError"]) {
        if (confirm(@"设置保存失败", d[@"text"], @"重试", nil))
            [self send:@{@"type" : @"retrySave"}];
    } else if ([type isEqual:@"message"]) {
        NSAlert *a = [NSAlert new];
        a.messageText = @"通知中心";
        a.informativeText = d[@"text"];
        [a runModal];
    }
}
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    completion(UNNotificationPresentationOptionList);
}
- (void)pause {
    [self send:@{@"type" : @"pause", @"active" : jsonBool(_hover || _modal || _stackOnly || _menu)}];
}
- (void)render:(BOOL)enter {
    if (!_panel)
        return;
    NSDictionary *i = _front;
    if (_latest && _recent.count) {
        NSMutableArray *buttons = [NSMutableArray array];
        for (NSDictionary *item in _recent)
            [buttons addObject:@[ @(1000 + buttons.count), item[@"title"] ]];
        NSDictionary *t = _settings[@"toast"];
        NSDictionary *page = @{
            @"width" : t[@"width"],
            @"margin" : t[@"margin"],
            @"x" : @0.5,
            @"follow" : _settings[@"follow"],
            @"page" : @YES,
            @"latest" : @YES,
            @"history" : @YES,
            @"close" : @YES,
            @"title" : @"最近通知",
            @"body" : @"",
            @"source" : @"通知中心",
            @"detail" : @"",
            @"status" : [NSString stringWithFormat:@"%lu 条", (unsigned long)_recent.count],
            @"expand" : @"",
            @"buttons" : buttons,
            @"summaries" : [_recent valueForKey:@"body"]
        };
        [(MDNToastView *)((__bridge NSPanel *)_panel).contentView show:page];
        return;
    }
    if (!i || _hidden) {
        mdn_panel_hide(_panel, NO);
        trace("appkit-hide");
        return;
    }
    NSDictionary *t = _settings[@"toast"];
    BOOL hidden = [i[@"hidden"] boolValue];
    if (hidden && _menu) {
        _menu = NO;
        [self pause];
    }
    BOOL detail = !hidden && (_hover || NSWorkspace.sharedWorkspace.voiceOverEnabled);
    NSNumber *progress = value(i[@"progress"]), *wait = value(i[@"wait"]);
    NSMutableArray *buttons = [NSMutableArray array];
    if (!hidden && _menu) {
        [buttons addObject:@[ @7, @"保留未读" ]];
        if ([i[@"group"] length])
            [buttons addObject:@[ @8, [i[@"muted"] boolValue] ? @"解除静音" : @"静音一小时" ]];
        if ([i[@"canRemind"] boolValue])
            for (NSNumber *n in @[ @5, @15, @60 ])
                [buttons addObject:@[ @(100 + n.intValue), [NSString stringWithFormat:@"%@ 分钟后", n] ]];
        if ([i[@"blocking"] boolValue])
            [buttons addObject:@[ @9, @"倒计时收起" ]];
    } else if (detail) {
        for (NSDictionary *action in i[@"actions"])
            [buttons addObject:@[ @(30 + buttons.count), action[@"label"] ]];
        if ([i[@"retry"] boolValue])
            [buttons addObject:@[ @51, @"重试" ]];
    }
    NSString *expand =
        _liveCount > 1 ? [NSString stringWithFormat:@"展开 %ld 条", (long)_liveCount] : @"查看全文";
    NSMutableDictionary *data = [@{
        @"profile" : _profile,
        @"width" : t[@"width"],
        @"margin" : t[@"margin"],
        @"lines" : t[@"bodyMaxLines"],
        @"topGap" : ([t[@"width"] doubleValue] == 343 && [t[@"margin"] doubleValue] == 17 ? @10 : t[@"margin"]),
        @"x" : _settings[@"x"],
        @"bottom" : _settings[@"bottom"],
        @"follow" : _settings[@"follow"],
        @"title" : i[@"title"],
        @"body" : i[@"body"],
        @"detail" : wait          ? [NSString stringWithFormat:@"等待答复 · %@ 秒", wait]
        : [i[@"ended"] boolValue] ? @"等待已结束"
                                  : i[@"detail"],
        @"source" : i[@"source"] ?: @"",
        @"status" : i[@"time"] ?: @"",
        @"hidden" : @(hidden),
        @"expand" : hidden ? @"" : expand,
        @"buttons" : buttons,
        @"more" : @(!hidden && !wait),
        @"close" : @YES,
        @"history" : @(!hidden),
        @"enter" : @(enter),
        @"replace" : @(enter),
        @"page" : @(detail),
        @"front" : @(detail),
        @"reduce" : @(NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion)
    } mutableCopy];
    if (_island && detail && _recent.count && !_menu) {
        NSMutableArray *buttons = [NSMutableArray array];
        for (NSUInteger j = 0; j < _recent.count; j++) {
            NSDictionary *row = _recent[j];
            if ([row[@"id"] isEqual:i[@"id"]])
                continue;
            [buttons addObject:@[ @(1000 + j), row[@"title"] ]];
        }
        data[@"recent"] = buttons;
        data[@"summaries"] = [_recent valueForKey:@"body"];
    }
    if (progress) {
        data[@"percent"] = [NSString stringWithFormat:@"%.0f%%", progress.doubleValue * 100];
        data[@"taskProgress"] = @YES;
    }
    if (_island && !detail && !hidden && !wait && ![i[@"critical"] boolValue] && ![i[@"actions"] count] &&
        _liveCount == 1)
        data[@"compactAfter"] = @2.4;
    NSPanel *panel = (__bridge NSPanel *)_panel;
    [(MDNToastView *)panel.contentView show:data];
    mdn_panel_progress(_panel,
                       progress         ? progress.doubleValue
                       : i[@"fraction"] ? [i[@"fraction"] doubleValue]
                                        : -1,
                       progress ? 0 : [i[@"seconds"] doubleValue]);
    trace("appkit-render");
}
- (void)press:(int)tag {
    if (_modal) {
        if (tag == MDNLeave)
            _hover = NO;
        return;
    }
    NSDictionary *i = _front;
    if (tag == MDNWake) {
        _latest = !i;
        _hidden = NO;
        tag = MDNEnter;
    }
    if (tag >= 1000 && (NSUInteger)(tag - 1000) < _recent.count) {
        self.selection = _recent[tag - 1000][@"id"];
        [self showHistory:0];
        return;
    }
    if (_latest && (tag == MDNClose || tag == MDNLeave || tag == MDNHistory)) {
        if (tag == MDNHistory)
            [self showHistory:0];
        self.recent = nil;
        _latest = _hover = NO;
        [self pause];
        [self render:NO];
        return;
    }
    if (tag == MDNEnter && _island) {
        _hover = YES;
        if (!i)
            [self pause];
        [self send:@{@"type" : @"recent"}];
    }
    if (!i)
        return;
    if (tag == MDNEnter || tag == MDNLeave) {
        _hover = tag == MDNEnter;
        if (!_hover) {
            self.recent = nil;
            _menu = NO;
            _hidden = _island;
        }
        [self pause];
        [self render:NO];
        return;
    }
    if (tag == MDNClose || tag == 7) {
        if (value(i[@"wait"]) && ![self ask:i title:@"收起并结束等待？" button:@"结束等待" input:nil])
            return;
        [self
            send:@{@"type" : @"close", @"id" : i[@"id"], @"unread" : jsonBool(tag == 7 || [i[@"hidden"] boolValue])}];
        return;
    }
    if ([i[@"hidden"] boolValue])
        return;
    if (tag == MDNHistory || tag == MDNManage) {
        [self showHistory:0];
        return;
    }
    if (tag == MDNExpand) {
        [self showHistory:8];
        return;
    }
    if (tag == MDNOpen) {
        if (_menu) {
            _menu = NO;
            [self pause];
            [self render:NO];
            return;
        }
        if ([i[@"link"] boolValue] && !value(i[@"wait"]))
            [self send:@{@"type" : @"bannerTap", @"id" : i[@"id"]}];
        else {
            self.selection = i[@"id"];
            [self showHistory:8];
        }
        return;
    }
    if (tag == MDNMore) {
        _menu = !_menu;
        [self pause];
        [self render:NO];
        return;
    }
    if (tag == 8)
        [self mute:i];
    else if (tag == 9)
        [self send:@{@"type" : @"snooze", @"id" : i[@"id"]}];
    else if (tag >= 100)
        [self send:@{@"type" : @"remind", @"id" : i[@"id"], @"minutes" : @(tag - 100)}];
    else if (tag == 51)
        [self retry:i];
    else if (tag >= 30 && (NSUInteger)(tag - 30) < [i[@"actions"] count])
        [self invoke:i action:i[@"actions"][tag - 30]];
    _menu = NO;
    [self pause];
    [self render:NO];
}
- (void)mute:(NSDictionary *)i {
    [self send:@{@"type" : @"mute", @"group" : i[@"group"], @"enabled" : jsonBool(![i[@"muted"] boolValue])}];
}
- (BOOL)ask:(NSDictionary *)i title:(NSString *)title button:(NSString *)button input:(NSView *)input {
    _modal = YES;
    [self pause];
    BOOL accepted = confirm(title, i[@"title"], button, input);
    _modal = NO;
    [self pause];
    return accepted;
}
- (void)retry:(NSDictionary *)i {
    if ([self ask:i title:@"重试原决定？" button:@"重试" input:nil])
        [self send:@{@"type" : @"retry", @"id" : i[@"id"], @"revision" : i[@"revision"]}];
}
- (void)invoke:(NSDictionary *)i action:(NSDictionary *)a {
    NSMutableDictionary *event =
        [@{@"type" : @"action", @"id" : i[@"id"], @"revision" : i[@"revision"], @"index" : a[@"index"]}
            mutableCopy];
    NSPopUpButton *options = [NSPopUpButton new];
    NSTextField *comment = [NSTextField textFieldWithString:@""];
    comment.placeholderString = @"批注（选填）";
    NSStackView *input = [NSStackView new];
    input.orientation = NSUserInterfaceLayoutOrientationVertical;
    if ([a[@"options"] count]) {
        [options addItemsWithTitles:a[@"options"]];
        [input addArrangedSubview:options];
    }
    if ([a[@"comment"] boolValue]) {
        [comment.widthAnchor constraintEqualToConstant:270].active = YES;
        [input addArrangedSubview:comment];
    }
    input.frame = NSMakeRect(0, 0, 280, MAX(32, input.fittingSize.height));
    if (([a[@"confirm"] boolValue] || input.arrangedSubviews.count) &&
        ![self ask:i
             title:[@"确认" stringByAppendingString:a[@"label"]]
            button:a[@"label"]
             input:input.arrangedSubviews.count ? input : nil])
        return;
    if (options.numberOfItems)
        event[@"option"] = @(options.indexOfSelectedItem);
    if ([a[@"comment"] boolValue])
        event[@"comment"] = comment.stringValue;
    [self send:event];
}
- (NSWindow *)window:(NSString *)title width:(CGFloat)w height:(CGFloat)h {
    NSWindow *window =
        [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, w, h)
                                    styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                                              NSWindowStyleMaskResizable | NSWindowStyleMaskMiniaturizable
                                      backing:NSBackingStoreBuffered
                                        defer:NO];
    window.title = title;
    window.releasedWhenClosed = NO;
    window.delegate = self;
    window.contentMinSize = NSMakeSize(MIN(w, 740), MIN(h, 380));
    [window center];
    return window;
}
- (void)show:(NSWindow *)window {
    [NSApp activateIgnoringOtherApps:YES];
    [window makeKeyAndOrderFront:nil];
}
- (void)windowWillClose:(NSNotification *)n {
    if (n.object == _settingsWindow) {
        [self endPreview];
        for (NSColorWell *well in _wells)
            [well deactivate];
    }
    if (n.object == _historyWindow) {
        _stackOnly = NO;
        [self pause];
        [self send:@{@"type" : @"history", @"visible" : @NO}];
        self.history = nil;
        self.rows = nil;
        [_table reloadData];
        _detail.string = @"";
    }
}
- (NSButton *)button:(NSString *)title action:(SEL)action {
    return [NSButton buttonWithTitle:title target:self action:action];
}
- (void)place:(NSView *)v in:(NSWindow *)w frame:(NSRect)r mask:(NSAutoresizingMaskOptions)mask {
    v.frame = r;
    v.autoresizingMask = mask;
    [w.contentView addSubview:v];
}
- (NSTextView *)textIn:(NSWindow *)w frame:(NSRect)r edit:(BOOL)edit {
    NSScrollView *sc = [NSTextView scrollableTextView];
    NSTextView *view = sc.documentView;
    view.editable = edit;
    view.richText = NO;
    view.textContainerInset = NSMakeSize(14, 16);
    view.allowsUndo = edit;
    view.automaticQuoteSubstitutionEnabled = NO;
    view.automaticDashSubstitutionEnabled = NO;
    view.font =
        edit ? [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular] : [NSFont systemFontOfSize:14];
    [self place:sc in:w frame:r mask:NSViewWidthSizable | NSViewHeightSizable];
    return view;
}
- (void)showHistory:(NSInteger)filter {
    if (!_historyWindow) {
        NSDictionary *size = _settings[@"history"];
        CGFloat w = MAX(780, [size[@"width"] doubleValue]), h = MAX(460, [size[@"height"] doubleValue]);
        NSWindow *window = self.historyWindow = [self window:@"通知中心" width:w height:h];
        self.search = [NSSearchField new];
        _search.placeholderString = @"搜索标题、正文或来源";
        _search.delegate = self;
        [self place:_search
                 in:window
              frame:NSMakeRect(16, h - 42, w - 410, 27)
               mask:NSViewWidthSizable | NSViewMinYMargin];
        self.filter = [NSPopUpButton new];
        [_filter addItemsWithTitles:@[
            @"全部", @"待处理", @"进行中", @"未读", @"任务异常", @"已结束", @"未送达", @"未上屏", @"在屏通知"
        ]];
        _filter.target = self;
        _filter.action = @selector(filterChanged:);
        [self place:_filter
                 in:window
              frame:NSMakeRect(w - 384, h - 44, 120, 30)
               mask:NSViewMinXMargin | NSViewMinYMargin];
        self.groups = [NSPopUpButton new];
        _groups.target = self;
        _groups.action = @selector(filterChanged:);
        [self place:_groups
                 in:window
              frame:NSMakeRect(w - 258, h - 44, 145, 30)
               mask:NSViewMinXMargin | NSViewMinYMargin];
        [self place:[self button:@"设置…" action:@selector(showSettings)]
                 in:window
              frame:NSMakeRect(w - 100, h - 44, 86, 30)
               mask:NSViewMinXMargin | NSViewMinYMargin];
        self.table = [NSTableView new];
        _table.headerView = nil;
        _table.rowHeight = 54;
        _table.allowsMultipleSelection = YES;
        _table.dataSource = self;
        _table.delegate = self;
        _table.target = self;
        _table.doubleAction = @selector(openSelected);
        NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:@"message"];
        column.width = 290;
        [_table addTableColumn:column];
        NSScrollView *sc = [NSScrollView new];
        sc.documentView = _table;
        sc.hasVerticalScroller = YES;
        [self place:sc in:window frame:NSMakeRect(14, 56, 310, h - 112) mask:NSViewHeightSizable];
        self.detail = [self textIn:window frame:NSMakeRect(332, 100, w - 346, h - 156) edit:NO];
        self.actions = [NSStackView new];
        [self place:_actions in:window frame:NSMakeRect(332, 56, w - 346, 36) mask:NSViewWidthSizable];
        NSArray *names = @[
            @"已读", @"未读", @"置顶", @"取消置顶", @"删除", @"撤销删除", @"复制原文", @"打开原文", @"5 分钟后",
            @"组静音"
        ];
        CGFloat x = 12;
        for (NSUInteger j = 0; j < names.count; j++) {
            NSButton *b = [self button:names[j] action:@selector(operation:)];
            b.tag = j;
            if (j == 8)
                self.remind = b;
            if (j == 9)
                self.muteButton = b;
            CGFloat width = [names[j] length] > 2 ? 82 : 60;
            [self place:b in:window frame:NSMakeRect(x, 14, width, 30) mask:0];
            x += width + 2;
        }
    }
    [_filter selectItemAtIndex:filter];
    _search.stringValue = @"";
    [_groups selectItemAtIndex:0];
    [self filterChanged:nil];
    [self show:_historyWindow];
}
- (void)filterChanged:(id)sender {
    _stackOnly = _filter.indexOfSelectedItem == 8;
    [self send:@{@"type" : @"history", @"visible" : @YES, @"stack" : jsonBool(_stackOnly)}];
    [self pause];
    [self reload];
}
- (void)controlTextDidChange:(NSNotification *)n {
    if (n.object == _settingsSearch)
        [self filterSettings];
    else
        [self reload];
}
- (void)reload {
    if (!_table)
        return;
    NSArray *all = _stackOnly ? _live : _history;
    NSString *group = _groups.indexOfSelectedItem > 0 ? _groups.titleOfSelectedItem : nil;
    NSMutableOrderedSet *names = [NSMutableOrderedSet orderedSetWithObject:@"全部分组"];
    NSMutableArray *rows = [NSMutableArray array];
    for (NSDictionary *i in all)
        if ([i[@"group"] length])
            [names addObject:i[@"group"]];
    [_groups removeAllItems];
    [_groups addItemsWithTitles:names.array];
    if (group && [names containsObject:group])
        [_groups selectItemWithTitle:group];
    else
        group = nil;
    for (NSDictionary *i in all) {
        if (group && ![group isEqual:i[@"group"]])
            continue;
        if (_search.stringValue.length &&
            ![[NSString stringWithFormat:@"%@ %@ %@ %@", i[@"title"], i[@"markdown"], i[@"source"], i[@"group"]]
                localizedCaseInsensitiveContainsString:_search.stringValue])
            continue;
        NSString *state = value(i[@"state"]);
        switch (_filter.indexOfSelectedItem) {
        case 1:
            if (![i[@"pending"] boolValue])
                continue;
            break;
        case 2:
            if (![state isEqual:@"running"])
                continue;
            break;
        case 3:
            if ([i[@"read"] boolValue])
                continue;
            break;
        case 4:
            if (![state isEqual:@"failed"] && ![state isEqual:@"interrupted"])
                continue;
            break;
        case 5:
            if (!state || [state isEqual:@"running"] || [state isEqual:@"interrupted"])
                continue;
            break;
        case 6:
            if (![i[@"retry"] boolValue])
                continue;
            break;
        case 7:
            if (![i[@"withheld"] boolValue])
                continue;
            break;
        }
        [rows addObject:i];
    }
    NSMutableSet *selected = [NSMutableSet set];
    for (NSDictionary *item in [self selected])
        [selected addObject:item[@"id"]];
    if (_selection && [[rows valueForKey:@"id"] containsObject:_selection]) {
        [selected removeAllObjects];
        [selected addObject:_selection];
        self.selection = nil;
    }
    self.rows = rows;
    [_table reloadData];
    NSIndexSet *indices = [rows
        indexesOfObjectsPassingTest:^BOOL(NSDictionary *item, __unused NSUInteger idx, __unused BOOL *stop) {
            return [selected containsObject:item[@"id"]];
        }];
    if (!indices.count && rows.count)
        indices = [NSIndexSet indexSetWithIndex:0];
    [_table selectRowIndexes:indices byExtendingSelection:NO];
    if (indices.count)
        [_table scrollRowToVisible:indices.firstIndex];
    [self updateDetail];
}
- (NSInteger)numberOfRowsInTableView:(NSTableView *)v {
    return _rows.count;
}
- (NSView *)tableView:(NSTableView *)v viewForTableColumn:(NSTableColumn *)col row:(NSInteger)row {
    NSDictionary *i = _rows[row];
    NSTextField *label = [v makeViewWithIdentifier:@"row" owner:self];
    if (!label) {
        label = [NSTextField labelWithString:@""];
        label.identifier = @"row";
        label.maximumNumberOfLines = 2;
        label.lineBreakMode = NSLineBreakByTruncatingTail;
    }
    label.stringValue = [NSString stringWithFormat:@"%@%@%@\n%@   %@", [i[@"pinned"] boolValue] ? @"★ " : @"",
                                                   [i[@"read"] boolValue] ? @"" : @"● ", i[@"title"],
                                                   i[@"time"] ?: @"", i[@"detail"]];
    return label;
}
- (NSArray *)selected {
    NSMutableArray *rows = [NSMutableArray array];
    [_table.selectedRowIndexes enumerateIndexesUsingBlock:^(NSUInteger i, __unused BOOL *stop) {
        if (i < self.rows.count)
            [rows addObject:self.rows[i]];
    }];
    return rows;
}
- (void)tableViewSelectionDidChange:(NSNotification *)n {
    [self updateDetail];
}
- (void)updateDetail {
    NSDictionary *i = self.selected.firstObject;
    _remind.title = [i[@"reminder"] boolValue] ? @"取消提醒" : @"5 分钟后";
    _remind.enabled = [i[@"canRemind"] boolValue];
    _muteButton.title = [i[@"muted"] boolValue] ? @"解除静音" : @"静音此组";
    _muteButton.enabled = [i[@"group"] length] > 0;
    for (NSView *v in _actions.arrangedSubviews)
        [v removeFromSuperview];
    _detail.string = i ? [NSString stringWithFormat:@"%@\n%@\n\n%@\n\n%@", i[@"title"], i[@"detail"],
                                                    i[@"markdown"] ?: @"", i[@"result"] ?: @""]
                       : @"";
    for (NSDictionary *a in i[@"actions"]) {
        NSButton *b = [self button:a[@"label"] action:@selector(historyAction:)];
        b.tag = [i[@"actions"] indexOfObjectIdenticalTo:a];
        [_actions addArrangedSubview:b];
    }
    if ([i[@"retry"] boolValue])
        [_actions addArrangedSubview:[self button:@"重试" action:@selector(retrySelected)]];
}
- (void)retrySelected {
    NSDictionary *i = self.selected.firstObject;
    if (i)
        [self retry:i];
}
- (void)historyAction:(NSButton *)sender {
    NSDictionary *i = self.selected.firstObject;
    if (i && (NSUInteger)sender.tag < [i[@"actions"] count])
        [self invoke:i action:i[@"actions"][sender.tag]];
}
- (void)openSelected {
    NSDictionary *i = self.selected.firstObject;
    if ([i[@"link"] boolValue])
        [self send:@{@"type" : @"tap", @"id" : i[@"id"]}];
}
- (void)deleteSelection {
    NSArray *ids = [self.selected valueForKey:@"id"];
    if (ids.count && confirm(@"删除选中的通知？", @"仍在等待答复的请求会结束。", @"删除", nil))
        [self send:@{@"type" : @"remove", @"ids" : ids}];
}
- (void)operation:(NSButton *)sender {
    NSArray *selected = self.selected;
    NSDictionary *i = selected.firstObject;
    NSArray *ids = [selected valueForKey:@"id"];
    if (sender.tag == 5) {
        if (_undo)
            [self send:@{@"type" : @"undo"}];
        return;
    }
    if (!i)
        return;
    switch (sender.tag) {
    case 0:
    case 1:
        [self send:@{@"type" : @"read", @"ids" : ids, @"read" : jsonBool(sender.tag == 0)}];
        break;
    case 2:
    case 3:
        [self send:@{@"type" : @"pin", @"ids" : ids, @"pinned" : jsonBool(sender.tag == 2)}];
        break;
    case 4:
        [self deleteSelection];
        break;
    case 6:
        if (i[@"markdown"]) {
            [NSPasteboard.generalPasteboard clearContents];
            [NSPasteboard.generalPasteboard setString:i[@"markdown"] forType:NSPasteboardTypeString];
        }
        break;
    case 7:
        [self openSelected];
        break;
    case 8:
        if ([i[@"canRemind"] boolValue])
            [self send:@{
                @"type" : @"remind",
                @"id" : i[@"id"],
                @"minutes" : [i[@"reminder"] boolValue] ? NSNull.null : @5
            }];
        break;
    case 9:
        if ([i[@"group"] length])
            [self mute:i];
        break;
    }
}
- (NSArray *)modes {
    return @[ @"daily", @"coding", @"focus", @"presentation", @"quiet" ];
}
- (NSArray *)positions {
    return @[ @"topRight", @"topCenter", @"topLeft", @"bottomRight", @"bottomCenter", @"bottomLeft" ];
}
- (NSArray *)themes {
    return @[ @"system", @"light", @"dark" ];
}
- (NSArray *)mirrors {
    return @[ @"off", @"whenHidden", @"always" ];
}
- (NSTextField *)field:(NSString *)label {
    NSTextField *field = [NSTextField textFieldWithString:@""];
    [field setAccessibilityLabel:label];
    field.placeholderString = @"默认";
    return field;
}
- (NSPopUpButton *)popup:(NSArray *)options {
    NSPopUpButton *menu = [NSPopUpButton new];
    [menu addItemsWithTitles:options];
    return menu;
}
- (NSButton *)check:(NSString *)title {
    return [NSButton checkboxWithTitle:title target:nil action:nil];
}
- (void)row:(NSString *)title controls:(NSArray<NSControl *> *)controls {
    NSView *row = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 536, 36)];
    NSTextField *label = [NSTextField labelWithString:title];
    if (!controls.count) {
        label.font = [NSFont boldSystemFontOfSize:13];
        label.textColor = NSColor.secondaryLabelColor;
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 260000
        if (@available(macOS 26.0, *))
            [label setAccessibilityRole:NSAccessibilityHeadingRole];
#endif
    }
    label.frame = NSMakeRect(22, 8, 172, 20);
    [row addSubview:label];
    CGFloat x = 194;
    NSString *keywords = title;
    for (NSControl *c in controls) {
        [c sizeToFit];
        CGFloat width = c.frame.size.width;
        if ([c isKindOfClass:NSPopUpButton.class]) {
            width = 160;
            [c setAccessibilityLabel:title];
        } else if ([c isKindOfClass:NSColorWell.class])
            width = 58;
        else if ([c isKindOfClass:NSTextField.class])
            width = 92;
        else if ([c isKindOfClass:NSButton.class])
            keywords = [keywords stringByAppendingString:((NSButton *)c).title];
        c.frame = NSMakeRect(x, 4, width, 28);
        [row addSubview:c];
        x += width + 10;
    }
    row.identifier = keywords;
    [_form addSubview:row];
}
- (void)filterSettings {
    NSString *query =
        [_settingsSearch.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
    NSView *heading = nil;
    CGFloat y = 0;
    for (NSView *row in _form.subviews) {
        row.hidden = YES;
        if (row.subviews.count == 1) {
            heading = row;
            continue;
        }
        if (query.length && ![heading.identifier localizedCaseInsensitiveContainsString:query] &&
            ![row.identifier localizedCaseInsensitiveContainsString:query])
            continue;
        if (heading.hidden) {
            heading.hidden = NO;
            [heading setFrameOrigin:NSMakePoint(0, y)];
            y += 36;
        }
        row.hidden = NO;
        [row setFrameOrigin:NSMakePoint(0, y)];
        y += 36;
    }
    _empty.hidden = y > 0;
    [_form setFrameSize:NSMakeSize(536, y + 12)];
    [_form scrollPoint:NSZeroPoint];
}
- (void)showSettings {
    if (!_settingsWindow) {
        NSWindow *w = self.settingsWindow = [self window:@"通知设置" width:560 height:550];
        w.styleMask &= ~NSWindowStyleMaskResizable;
        self.settingsSearch = [NSSearchField new];
        _settingsSearch.placeholderString = @"搜索设置";
        _settingsSearch.delegate = self;
        [self place:_settingsSearch in:w frame:NSMakeRect(20, 506, 520, 26) mask:0];
        NSScrollView *scroll = [NSScrollView new];
        scroll.hasVerticalScroller = YES;
        scroll.drawsBackground = NO;
        [self place:scroll in:w frame:NSMakeRect(0, 58, 560, 438) mask:0];
        scroll.documentView = self.form = [MDNSettingsForm new];
        self.empty = [NSTextField labelWithString:@"没有匹配的设置"];
        _empty.alignment = NSTextAlignmentCenter;
        [self place:_empty in:w frame:NSMakeRect(20, 306, 520, 24) mask:0];
        [self row:@"通用" controls:@[]];
        [self row:@"通知模式"
            controls:@[ self.focus = [self popup:@[ @"日常", @"编程", @"专注", @"演示", @"安静" ]] ]];
        [self row:@"外观" controls:@[ self.theme = [self popup:@[ @"跟随系统", @"浅色", @"深色" ]] ]];
        [self row:@"系统通知镜像"
            controls:@[ self.mirror = [self popup:@[ @"关闭", @"仅未展示时", @"始终" ]] ]];
        [self row:@"启动与声音"
            controls:@[ self.login = [self check:@"登录时启动"], self.sound = [self check:@"提示音"] ]];
        [self row:@"隐私" controls:@[ self.redact = [self check:@"录屏时隐藏内容"] ]];
        [self row:@"定时静默（开始 / 结束）"
            controls:@[
                self.quiet = [self check:@"启用"], self.start = [self field:@"开始时间"],
                self.end = [self field:@"结束时间"]
            ]];
        [self row:@"停留秒数（0.1–60）" controls:@[ self.dwell = [self field:@"停留秒数"] ]];
        [self row:@"横幅与灵动岛" controls:@[]];
        [self row:@"显示方式"
            controls:@[
                self.useIsland = [self check:@"使用灵动岛"], self.follow = [self check:@"跟随指针所在屏幕"]
            ]];
        [self row:@"横幅位置"
            controls:@[ self.position =
                            [self popup:@[ @"右上", @"顶部居中", @"左上", @"右下", @"底部居中", @"左下" ]] ]];
        [self row:@"宽度 / 边距"
            controls:@[ self.width = [self field:@"宽度"], self.margin = [self field:@"边距"] ]];
        [self row:@"正文行数（1–20）" controls:@[ self.lines = [self field:@"正文行数"] ]];
        [self row:@"触发区域宽度 / 高度"
            controls:@[
                self.triggerWidth = [self field:@"触发区宽度"],
                self.triggerHeight = [self field:@"触发区高度"]
            ]];
        [self row:@"悬停延迟（毫秒）" controls:@[ self.delay = [self field:@"悬停延迟"] ]];
        [self row:@"横幅主题" controls:@[]];
        self.metrics = @[
            [self field:@"字号"], [self field:@"圆角"], [self field:@"左右内边距"], [self field:@"不透明度"]
        ];
        [self row:@"字号 / 圆角" controls:@[ _metrics[0], _metrics[1] ]];
        [self row:@"左右内边距 / 不透明度 %" controls:@[ _metrics[2], _metrics[3] ]];
        self.wells = [NSMutableArray array];
        for (NSString *mode in @[ @"浅色", @"深色" ]) {
            NSMutableArray *group = [NSMutableArray array];
            for (NSString *key in @[ @"背景", @"标题", @"正文", @"进度" ]) {
                NSColorWell *well = [NSColorWell new];
                well.target = self;
                well.action = @selector(changeProfileColor:);
                well.toolTip = [mode stringByAppendingString:key];
                [well setAccessibilityLabel:well.toolTip];
                [group addObject:well];
            }
            [_wells addObjectsFromArray:group];
            [self row:[mode stringByAppendingString:@"背景 / 标题 / 正文 / 进度"] controls:group];
        }
        [self row:@"系统材质与配色"
            controls:@[ [self button:@"恢复横幅默认主题" action:@selector(resetProfile)] ]];
        [self row:@"工具" controls:@[]];
        [self row:@"测试通知"
            controls:@[
                self.sample = [self popup:@[ @"普通", @"长文", @"进度", @"审批", @"选项" ]],
                [self button:@"发送测试" action:@selector(test)]
            ]];
        [self row:@"命令行与脚本"
            controls:@[
                [self button:@"安装 mdn" action:@selector(installCli)], [self button:@"脚本工作台…"
                                                                              action:@selector(showWorkshop)]
            ]];
        [self place:[self button:@"预览通知" action:@selector(previewSettings)]
                 in:w
              frame:NSMakeRect(16, 14, 110, 32)
               mask:0];
        [self place:[self button:@"撤销修改" action:@selector(loadSettings)]
                 in:w
              frame:NSMakeRect(318, 14, 110, 32)
               mask:0];
        NSButton *save = [self button:@"保存" action:@selector(save)];
        save.keyEquivalent = @"\r";
        [self place:save in:w frame:NSMakeRect(434, 14, 110, 32) mask:0];
    }
    if (!_settingsWindow.visible) {
        _settingsSearch.stringValue = @"";
        [self filterSettings];
        [self loadSettings];
    }
    [self show:_settingsWindow];
}
- (NSArray *)metricKeys {
    return @[ @"fontSize", @"radius", @"padding", @"opacity" ];
}
- (void)loadProfile:(NSDictionary *)profile {
    self.draft = [profile mutableCopy];
    for (NSUInteger i = 0; i < _metrics.count; i++)
        _metrics[i].stringValue = [profile[self.metricKeys[i]] stringValue] ?: @"";
    for (NSUInteger i = 0; i < _wells.count; i++) {
        NSColorWell *well = _wells[i];
        [well deactivate];
        well.appearance =
            [NSAppearance appearanceNamed:i < 4 ? NSAppearanceNameAqua : NSAppearanceNameDarkAqua];
        NSColor *color = mdn_color(profile[i < 4 ? @"light" : @"dark"][i % 4]);
        well.color = color ?: @[
            NSColor.windowBackgroundColor, NSColor.labelColor, NSColor.secondaryLabelColor,
            NSColor.controlAccentColor
        ][i % 4];
    }
}
- (void)resetProfile {
    [self loadProfile:@{}];
}
- (void)changeProfileColor:(NSColorWell *)well {
    NSUInteger index = [_wells indexOfObject:well];
    NSString *key = index < 4 ? @"light" : @"dark";
    NSMutableArray *colors =
        [_draft[key] mutableCopy]
            ?: [NSMutableArray arrayWithArray:@[ NSNull.null, NSNull.null, NSNull.null, NSNull.null ]];
    NSColor *c = [well.color colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    if (!c)
        return;
    colors[index % 4] =
        [NSString stringWithFormat:@"#%02lX%02lX%02lX", lround(c.redComponent * 255),
                                   lround(c.greenComponent * 255), lround(c.blueComponent * 255)];
    _draft[key] = colors;
}
- (BOOL)invalid:(NSTextField *)field hint:(NSString *)hint {
    _settingsSearch.stringValue = @"";
    [self filterSettings];
    [field scrollRectToVisible:field.bounds];
    [_settingsWindow makeFirstResponder:field];
    NSAlert *alert = [NSAlert new];
    alert.messageText = [NSString stringWithFormat:@"请检查%@", field.accessibilityLabel];
    alert.informativeText = hint;
    [alert beginSheetModalForWindow:_settingsWindow completionHandler:nil];
    return NO;
}
- (BOOL)validateSettings {
    NSArray *fields = @[ _dwell, _width, _margin, _lines, _triggerWidth, _triggerHeight, _delay ];
    NSArray *min = @[ @0.1, @160, @0, @1, @40, @4, @0, @10, @0, @6, @60 ];
    NSArray *max = @[ @60, @1200, @80, @20, @600, @80, @1500, @32, @48, @32, @100 ];
    NSUInteger i = 0;
    for (NSTextField *field in [fields arrayByAddingObjectsFromArray:_metrics]) {
        NSString *key = i < fields.count ? nil : self.metricKeys[i - fields.count];
        if (key && !field.stringValue.length)
            [_draft removeObjectForKey:key];
        else {
            double n = field.doubleValue;
            BOOL integer = i >= 3 && !key;
            if (![field.stringValue rangeOfString:@"^[0-9]+([.][0-9]+)?$" options:NSRegularExpressionSearch]
                     .length ||
                !isfinite(n) || n < [min[i] doubleValue] || n > [max[i] doubleValue] ||
                (integer && n != floor(n)))
                return [self invalid:field
                                hint:[NSString stringWithFormat:@"请输入 %@ 到 %@ 之间的%@。", min[i], max[i],
                                                                integer ? @"整数" : @"数值"]];
            if (key)
                _draft[key] = @(n);
        }
        i++;
    }
    for (NSTextField *field in @[ _start, _end ])
        if (![field.stringValue rangeOfString:@"^([01]?[0-9]|2[0-3]):[0-5][0-9]$"
                                      options:NSRegularExpressionSearch]
                 .length)
            return [self invalid:field hint:@"请使用 24 小时制，例如 22:30。"];
    return YES;
}
- (void)endPreview {
    if (_previewPanel)
        mdn_panel_destroy(_previewPanel);
    _previewPanel = NULL;
}
- (void)previewSettings {
    if (![self validateSettings])
        return;
    [self endPreview];
    BOOL island = _useIsland.state == 1;
    _previewPanel = mdn_panel_create(NULL, NULL, island);
    NSPanel *panel = (__bridge NSPanel *)_previewPanel;
    BOOL dark =
        _theme.indexOfSelectedItem == 0
            ? [[NSUserDefaults.standardUserDefaults stringForKey:@"AppleInterfaceStyle"] isEqual:@"Dark"]
            : _theme.indexOfSelectedItem == 2;
    panel.appearance = [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
    NSInteger pos = _position.indexOfSelectedItem;
    double width = _width.doubleValue, margin = _margin.doubleValue;
    if (island != _island && width == (_island ? 448 : 343) && margin == (_island ? 8 : 17)) {
        width = island ? 448 : 343;
        margin = island ? 8 : 17;
    }
    [(MDNToastView *)panel.contentView show:@{
        @"profile" : [_draft copy],
        @"width" : @(width),
        @"margin" : @(margin),
        @"topGap" : @(width == 343 && margin == 17 ? 10 : margin),
        @"lines" : @(_lines.integerValue),
        @"follow" : jsonBool(_follow.state == 1),
        @"bottom" : @(!island && pos >= 3),
        @"x" : @(island ? 0.5 : 1. - (pos % 3) * 0.5),
        @"title" : @"通知预览",
        @"body" : @"正在整理文件。预览将在 5 秒后关闭，不会写入历史。",
        @"detail" : @"文件同步",
        @"source" : @"通知中心",
        @"expand" : @"",
        @"buttons" : @[],
        @"enter" : @YES,
        @"taskProgress" : @YES,
        @"percent" : @"65%"
    }];
    mdn_panel_progress(_previewPanel, 0.65, 0);
}
- (void)loadSettings {
    if (!_settingsWindow || !_settings)
        return;
    [self endPreview];
    [self loadProfile:_profile];
    _useIsland.state = _island;
    _follow.state = [_settings[@"follow"] boolValue];
    _login.state = [_settings[@"login"] boolValue];
    _dwell.doubleValue = [_settings[@"dwell"] doubleValue];
    _sound.state = [_settings[@"sound"] boolValue];
    _redact.state = [_settings[@"redact"] boolValue];
    NSDictionary *quiet = _settings[@"quiet"], *toast = _settings[@"toast"];
    _quiet.state = [quiet[@"enabled"] boolValue];
    _start.stringValue = quiet[@"start"] ?: @"22:00";
    _end.stringValue = quiet[@"end"] ?: @"08:00";
    _width.doubleValue = [toast[@"width"] doubleValue];
    _margin.doubleValue = [toast[@"margin"] doubleValue];
    _lines.integerValue = [toast[@"bodyMaxLines"] integerValue];
    _triggerWidth.integerValue = [toast[@"islandTriggerWidth"] integerValue];
    _triggerHeight.integerValue = [toast[@"islandTriggerHeight"] integerValue];
    _delay.integerValue = [toast[@"islandTriggerDelayMs"] integerValue];
    [_focus selectItemAtIndex:[self.modes indexOfObject:_settings[@"focus"]]];
    [_theme selectItemAtIndex:[self.themes indexOfObject:_settings[@"theme"]]];
    [_position selectItemAtIndex:[self.positions indexOfObject:_settings[@"position"] ?: @"topRight"]];
    [_mirror selectItemAtIndex:[self.mirrors indexOfObject:_settings[@"mirror"] ?: @"off"]];
}
- (void)installCli {
    [self send:@{@"type" : @"installCli"}];
}
- (void)test {
    [self send:@{
        @"type" : @"test",
        @"kind" : @[ @"plain", @"long", @"progress", @"approval", @"choice" ][_sample.indexOfSelectedItem]
    }];
}
- (void)save {
    if (![self validateSettings])
        return;
    [self endPreview];
    [self send:@{
        @"type" : @"configure",
        @"profile" : _draft,
        @"focus" : self.modes[_focus.indexOfSelectedItem],
        @"dwell" : @(_dwell.doubleValue),
        @"island" : jsonBool(_useIsland.state == 1),
        @"follow" : jsonBool(_follow.state == 1),
        @"login" : jsonBool(_login.state == 1),
        @"sound" : jsonBool(_sound.state == 1),
        @"redact" : jsonBool(_redact.state == 1),
        @"theme" : self.themes[_theme.indexOfSelectedItem],
        @"position" : self.positions[_position.indexOfSelectedItem],
        @"mirror" : self.mirrors[_mirror.indexOfSelectedItem],
        @"quiet" :
            @{@"enabled" : jsonBool(_quiet.state == 1), @"start" : _start.stringValue, @"end" : _end.stringValue},
        @"width" : @(_width.doubleValue),
        @"margin" : @(_margin.doubleValue),
        @"lines" : @(MAX(1, _lines.integerValue)),
        @"trigger" : @[
            @(MAX(0, _triggerWidth.integerValue)), @(MAX(0, _triggerHeight.integerValue)),
            @(MAX(0, _delay.integerValue))
        ]
    }];
}
- (void)showWorkshop {
    if (!_workshop) {
        NSWindow *w = self.workshop = [self window:@"脚本工作台" width:760 height:530];
        self.scripts = [NSPopUpButton new];
        _scripts.target = self;
        _scripts.action = @selector(readScript:);
        [self place:_scripts in:w frame:NSMakeRect(18, 480, 205, 28) mask:NSViewMinYMargin];
        self.scriptName = [NSTextField textFieldWithString:@""];
        _scriptName.placeholderString = @"脚本名（不含 .js）";
        [self place:_scriptName in:w frame:NSMakeRect(235, 482, 188, 25) mask:NSViewMinYMargin];
        self.editor = [self textIn:w frame:NSMakeRect(18, 68, 724, 396) edit:YES];
        self.input = [NSTextField textFieldWithString:@"{}"];
        [self place:_input in:w frame:NSMakeRect(18, 22, 530, 26) mask:NSViewWidthSizable];
        NSInteger j = 0;
        for (NSString *title in @[ @"新建示例", @"保存", @"删除", @"运行已保存脚本" ]) {
            NSButton *b = [self button:title action:@selector(script:)];
            b.tag = j;
            [self place:b
                     in:w
                  frame:j == 3 ? NSMakeRect(560, 20, 180, 30) : NSMakeRect(440 + j * 95, 480, 90, 30)
                   mask:j == 3 ? NSViewMinXMargin : NSViewMinYMargin];
            j++;
        }
    }
    [self send:@{@"type" : @"scripts"}];
    [self show:_workshop];
}
- (void)readScript:(id)sender {
    if (_scripts.indexOfSelectedItem > 0 &&
        (!_editor.string.length || confirm(@"载入脚本？", @"编辑区未保存的更改将丢失。", @"载入", nil)))
        [self send:@{@"type" : @"readScript", @"name" : _scripts.titleOfSelectedItem}];
}
- (void)script:(NSButton *)b {
    NSString *name = _scriptName.stringValue;
    switch (b.tag) {
    case 0:
        if (!_editor.string.length || confirm(@"载入示例？", @"编辑区未保存的更改将丢失。", @"载入", nil)) {
            _input.stringValue = @"{\"total\":12,\"failed\":1}";
            [self send:@{@"type" : @"template"}];
        }
        break;
    case 1:
        if (![_scripts.itemTitles containsObject:name] || confirm(@"覆盖脚本？", name, @"保存", nil))
            [self send:@{@"type" : @"saveScript", @"name" : name, @"text" : _editor.string}];
        break;
    case 2:
        if (confirm(@"删除脚本？", name, @"删除", nil))
            [self send:@{@"type" : @"deleteScript", @"name" : name}];
        break;
    case 3: {
        id input =
            [NSJSONSerialization JSONObjectWithData:[_input.stringValue dataUsingEncoding:NSUTF8StringEncoding]
                                            options:NSJSONReadingFragmentsAllowed
                                              error:NULL];
        if (input)
            [self send:@{@"type" : @"runScript", @"name" : name, @"input" : input}];
        else
            NSBeep();
        break;
    }
    }
}
@end

static void clicked(const void *context, int tag, __unused const void *bytes, __unused size_t length) {
    [(__bridge MDNApp *)context press:tag];
}
void mdn_dispatch(const uint8_t *bytes, size_t length) {
    @autoreleasepool {
        NSData *copy = [NSData dataWithBytes:bytes length:length];
        dispatch_async(dispatch_get_main_queue(), ^{
            NSDictionary *d = [NSJSONSerialization JSONObjectWithData:copy options:0 error:NULL];
            if ([d[@"version"] integerValue] == 1)
                [(MDNApp *)NSApp.delegate dispatch:d[@"command"]];
        });
    }
}
void mdn_run(const void *context, MDNPost post) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        MDNApp *app = [MDNApp new];
        app.context = context;
        app.post = post;
        NSApp.delegate = app;
        [NSApp run];
        if (app.keyboard)
            [NSEvent removeMonitor:app.keyboard];
        [app.captureTimer invalidate];
        app.post = NULL;
        NSApp.delegate = nil;
        if (app.panel)
            mdn_panel_destroy(app.panel);
    }
}
