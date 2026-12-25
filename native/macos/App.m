#import "../../src/appkit_toast.m"
#import "Native.h"
#import "Windows.h"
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
static void trace(const char *event) {
    if (getenv("NC_TRACE") && strcmp(getenv("NC_TRACE"), "0"))
        fprintf(stderr, "NCTRACE\t%.0f\t%s\tprovider=appkit\n", NSDate.date.timeIntervalSince1970 * 1e9, event);
}

@interface MDNApp : NSObject <NSApplicationDelegate, MDNWindowHost, UNUserNotificationCenterDelegate>
@property(strong) MDNHistoryWindow *inbox;
@property(strong) MDNSettingsWindow *preferences;
@property const void *context;
@property MDNPost post;
@property void *panel;
@property(strong) NSDictionary *profile;
@property BOOL island, windowMode, hover, menu, hidden, modal;
@property NSInteger panelMode;
@property(strong) NSMutableDictionary *form;
@property(strong) NSTimer *captureTimer;
@property(strong) NSStatusItem *status;
@property(strong) NSDictionary *settings, *front, *tray;
@property(strong) NSArray *live, *recent;
@property BOOL latest;
@property(strong) id keyboard;
@property NSInteger liveCount;
@end
@interface MDNApp ()
- (void)press:(int)tag text:(NSString *)text;
- (void)cancelForm;
- (void)submitForm:(NSString *)text;
- (void)startFormForAction:(NSDictionary *)action index:(NSUInteger)index;
- (void)startFormForRetry;
- (void)startFormForClose:(NSDictionary *)item unread:(BOOL)unread;
- (void)sendAction:(NSDictionary *)action index:(NSUInteger)index option:(NSInteger)option comment:(NSString *)comment;
@end
static void clicked(const void *, int, const void *, size_t);
@implementation MDNApp
- (instancetype)init {
    if ((self = [super init])) {
        _inbox = [MDNHistoryWindow new];
        _preferences = [MDNSettingsWindow new];
        _inbox.host = _preferences.host = self;
    }
    return self;
}
- (void)showSettings {
    [_preferences showSettings];
}
- (void)previewRadius:(NSInteger)radius {
    ((MDNToastView *)((__bridge NSPanel *)_panel).contentView).islandRadius = radius;
}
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
    self.captureTimer = [NSTimer
        scheduledTimerWithTimeInterval:0.25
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
                                         if (app.preferences.window.isKeyWindow)
                                             return [app.preferences handleKey:event];
                                         if (app.inbox.window.isKeyWindow)
                                             return [app.inbox handleKey:event];
                                         NSPanel *panel = (__bridge NSPanel *)app.panel;
                                         if (event.keyCode == 53 && panel.visible &&
                                             !panel.ignoresMouseEvents) {
                                             if (app.form)
                                                 [app cancelForm];
                                             else
                                                 [app press:MDNClose text:nil];
                                             return nil;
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
        [d[@"silenced"] boolValue] ? @"解除手动静默" : @"静默一小时", @"发送测试通知", @"设置…",
        @"退出"
    ];
    for (NSUInteger i = 0; i < labels.count; i++) {
        if (i == 3 || i == 6 || i == 7)
            [m addItem:NSMenuItem.separatorItem];
        NSMenuItem *item = [m addItemWithTitle:labels[i]
                                        action:@selector(menuItem:)
                                 keyEquivalent:i == 7 ? @"q" : @""];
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
        [_inbox showHistory:item.tag];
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
        for (NSString *key in _preferences.metricKeys)
            if (!value(profile[key]))
                [profile removeObjectForKey:key];
        self.profile = profile;
        BOOL island = [t[@"backend"] isEqual:@"island"];
        BOOL windowMode = [t[@"backend"] isEqual:@"window"];
        NSInteger mode = windowMode ? 2 : (island ? 1 : 0);
        if (_panel && mode != _panelMode) {
            _hidden = NO;
            mdn_panel_destroy(_panel);
            _panel = NULL;
            _hover = _menu = NO;
            [self pause];
        }
        _panelMode = mode;
        _island = island;
        _windowMode = windowMode;
        if (!_panel)
            _panel = mdn_panel_create(clicked, (__bridge const void *)self, mode);
        if (island)
            mdn_panel_watch(_panel, [_settings[@"follow"] boolValue], [t[@"islandTriggerWidth"] intValue],
                            [t[@"islandTriggerHeight"] intValue], [t[@"islandTriggerDelayMs"] intValue]);
        NSString *theme = _settings[@"theme"];
        NSApp.appearance = [theme isEqual:@"dark"]    ? [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua]
                           : [theme isEqual:@"light"] ? [NSAppearance appearanceNamed:NSAppearanceNameAqua]
                                                      : nil;
        [_preferences loadSettings];
    } else if ([type isEqual:@"recent"]) {
        if (!_latest || _front)
            return;
        self.recent = d[@"items"];
        if (!_recent.count) {
            _latest = _hover = NO;
            [self pause];
        }
        [self render:NO];
    } else if ([type isEqual:@"notifications"]) {
        self.live = d[@"items"];
        _liveCount = [d[@"count"] integerValue];
        NSDictionary *next = _live.firstObject;
        BOOL changed = ![_front[@"id"] isEqual:next[@"id"]];
        if (changed && (_front || next)) {
            _latest = NO;
            self.recent = nil;
            _hidden = NO;
            self.form = nil;
            if (_hover || _menu) {
                _menu = _hover = NO;
                [self pause];
            }
        }
        self.front = next;
        [self render:changed];
        if (_inbox.stackOnly)
            [_inbox reload];
    } else if ([type isEqual:@"history"]) {
        [_inbox updateHistory:d[@"items"] undo:[d[@"undo"] boolValue]];
        if (_inbox.window.visible && !_inbox.stackOnly)
            trace("history-reload");
    } else if ([type isEqual:@"window"]) {
        if ([d[@"name"] isEqual:@"settings"])
            [self showSettings];
        else
            [_inbox showHistory:0];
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
    } else if ([type isEqual:@"saveError"]) {
        [_preferences saveFailed];
        if (confirm(@"设置保存失败", d[@"text"], @"重试", nil)) {
            [_preferences retrySaveStarted];
            [self send:@{@"type" : @"retrySave"}];
        }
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
    [self send:@{@"type" : @"pause",
                 @"active" : jsonBool(_hover || _modal || _inbox.stackOnly || _menu || self.form != nil)}];
}
- (void)render:(BOOL)enter {
    if (!_panel)
        return;
    NSDictionary *i = _front;
    if (_latest && _recent.count) {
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
            @"recent" : _recent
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
    BOOL formActive = self.form != nil;
    NSDictionary *formAction = formActive ? self.form[@"action"] : nil;
    NSArray *formOptions = [formAction[@"options"] isKindOfClass:NSArray.class] ? formAction[@"options"] : @[];
    NSString *formLabel = formAction[@"label"] ?: @"确认";
    NSInteger formSelected = [self.form[@"option"] integerValue];
    NSMutableArray *buttons = [NSMutableArray array];
    if (formActive) {
        for (NSUInteger j = 0; j < formOptions.count; j++)
            [buttons addObject:@[ @(200 + j), formOptions[j], @"default" ]];
        if (formOptions.count && formSelected >= 0 && formSelected < (NSInteger)formOptions.count)
            formLabel = [NSString stringWithFormat:@"%@ · %@", formLabel, formOptions[formSelected]];
        [buttons addObject:@[ @(MDNConfirm), formLabel,
                              [formAction[@"style"] isEqual:@"danger"] ? @"danger" : @"primary" ]];
    } else if (!hidden && _menu) {
        [buttons addObject:@[ @7, @"保留未读" ]];
        if ([i[@"group"] length])
            [buttons addObject:@[ @8, [i[@"muted"] boolValue] ? @"解除静音" : @"静音一小时" ]];
        if ([i[@"canRemind"] boolValue])
            for (NSNumber *n in @[ @5, @15, @60 ])
                [buttons addObject:@[ @(100 + n.intValue), [NSString stringWithFormat:@"%@ 分钟后", n] ]];
        if ([i[@"blocking"] boolValue])
            [buttons addObject:@[ @9, @"倒计时收起" ]];
    } else if (!hidden) {
        for (NSDictionary *action in i[@"actions"]) {
            NSString *label = actionTitle(action);
            [buttons addObject:@[ @(30 + buttons.count), label, action[@"style"] ?: @"default" ]];
        }
        if ([i[@"retry"] boolValue])
            [buttons addObject:@[ @51, @"重试…", @"default" ]];
    }
    NSString *expand = formActive ? @"取消"
        : _liveCount > 1 ? [NSString stringWithFormat:@"还有 %ld 条", (long)_liveCount - 1] : @"查看全文";
    NSRect tray = NSZeroRect;
    if (_windowMode && _status.button.window) {
        tray = [_status.button convertRect:_status.button.bounds toView:nil];
        tray = [_status.button.window convertRectToScreen:tray];
    }
    NSMutableDictionary *data = [@{
        @"trayX" : @(NSMidX(tray)),
        @"trayTop" : @(NSMinY(tray)),
        @"profile" : _profile,
        @"width" : t[@"width"],
        @"margin" : t[@"margin"],
        @"lines" : t[@"bodyMaxLines"],
        @"topGap" : ([t[@"width"] doubleValue] == 343 && [t[@"margin"] doubleValue] == 17 ? @10 : t[@"margin"]),
        @"x" : _settings[@"x"],
        @"bottom" : @(_windowMode ? NO : [_settings[@"bottom"] boolValue]),
        @"follow" : _settings[@"follow"],
        @"title" : i[@"title"],
        @"body" : i[@"body"],
        @"detail" : wait ? [NSString stringWithFormat:@"%@ · %@ 秒", [i[@"status"] length] ? i[@"status"] : @"等待答复", wait]
                         : i[@"detail"],
        @"source" : i[@"source"] ?: @"",
        @"timestamp" : i[@"timestamp"] ?: @0,
        @"hidden" : @(hidden),
        @"expand" : hidden && !formActive ? @"" : expand,
        @"buttons" : buttons,
        @"more" : @(!hidden && !wait && !formActive),
        @"menu" : @(_menu && !formActive),
        @"close" : @(!hidden && !formActive),
        @"history" : @(!hidden && !formActive),
        @"enter" : @(enter),
        @"replace" : @(enter),
        @"page" : @(detail || formActive),
        @"front" : @(formActive ? NO : detail),
        @"reduce" : @(NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion)
    } mutableCopy];
    if (formActive) {
        data[@"form"] = @YES;
        data[@"selected"] = @(formSelected >= 0 ? 200 + formSelected : -1);
        data[@"needsChoice"] = jsonBool(formOptions.count > 0 && formSelected < 0);
        data[@"danger"] = jsonBool([formAction[@"style"] isEqual:@"danger"] ||
                                   [self.form[@"kind"] isEqual:@"close"]);
        if ([formAction[@"comment"] boolValue])
            data[@"comment"] = self.form[@"comment"] ?: @"";
    }
    if (progress) {
        data[@"percent"] = [NSString stringWithFormat:@"%.0f%%", progress.doubleValue * 100];
        data[@"taskProgress"] = @YES;
    }
    if (_island && !detail && !hidden && !wait && !formActive && ![i[@"critical"] boolValue] && !buttons.count &&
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
- (void)press:(int)tag text:(NSString *)text {
    if (self.form) {
        if (tag == MDNConfirm) {
            [self submitForm:text];
            return;
        }
        if (tag >= 200 && tag < 300) {
            self.form[@"option"] = @(tag - 200);
            if (self.form[@"comment"] != nil)
                self.form[@"comment"] = text ?: @"";
            [self render:NO];
            return;
        }
        if (tag == MDNExpand || tag == MDNClose) {
            [self cancelForm];
            return;
        }
        if (tag == MDNEnter) {
            _hover = YES;
            return;
        }
        if (tag == MDNLeave) {
            _hover = NO;
            return;
        }
        return;
    }
    if (_modal) {
        if (tag == MDNLeave)
            _hover = NO;
        return;
    }
    NSDictionary *i = _front;
    if (tag == MDNWake) {
        _hidden = NO;
        if (!i) {
            _latest = _hover = YES;
            [self pause];
            [self send:@{@"type" : @"recent"}];
            return;
        }
        tag = MDNEnter;
    }
    if (tag >= 1000 && (NSUInteger)(tag - 1000) < _recent.count) {
        _inbox.selection = _recent[tag - 1000][@"id"];
        tag = MDNHistory;
    }
    if (_latest && (tag == MDNClose || tag == MDNLeave || tag == MDNHistory)) {
        if (tag == MDNHistory)
            [_inbox showHistory:0];
        self.recent = nil;
        _latest = _hover = NO;
        [self pause];
        if (tag == MDNClose)
            mdn_panel_hide(_panel, YES);
        else
            [self render:NO];
        return;
    }
    if (!i)
        return;
    if (tag == MDNEnter || tag == MDNLeave) {
        _hover = tag == MDNEnter;
        if (!_hover)
            _menu = NO;
        [self pause];
        [self render:NO];
        return;
    }
    if (tag == MDNClose || tag == 7) {
        if (value(i[@"wait"])) {
            [self startFormForClose:i unread:(tag == 7 || [i[@"hidden"] boolValue])];
            return;
        }
        [self send:@{
            @"type" : @"close",
            @"id" : i[@"id"],
            @"unread" : jsonBool(tag == 7 || [i[@"hidden"] boolValue])
        }];
        return;
    }
    if ([i[@"hidden"] boolValue])
        return;
    if (tag == MDNHistory || tag == MDNManage) {
        [_inbox showHistory:0];
        return;
    }
    if (tag == MDNExpand) {
        if (i)
            _inbox.selection = i[@"id"];
        [_inbox showHistory:8];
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
            _inbox.selection = i[@"id"];
            [_inbox showHistory:8];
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
    else if (tag == 51) {
        [self startFormForRetry];
        return;
    } else if (tag >= 30 && (NSUInteger)(tag - 30) < [i[@"actions"] count]) {
        NSDictionary *action = i[@"actions"][tag - 30];
        if ([action[@"confirm"] boolValue] || [action[@"options"] count] || [action[@"comment"] boolValue]) {
            [self startFormForAction:action index:(NSUInteger)(tag - 30)];
            return;
        }
        [self sendAction:action index:(NSUInteger)(tag - 30) option:-1 comment:nil];
    }
    _menu = NO;
    [self pause];
    [self render:NO];
}
- (void)startFormForAction:(NSDictionary *)action index:(NSUInteger)index {
    NSMutableDictionary *form =
        [@{ @"kind" : @"action", @"index" : @(index), @"action" : action ?: @{}, @"option" : @(-1) } mutableCopy];
    if ([action[@"comment"] boolValue])
        form[@"comment"] = @"";
    self.form = form;
    _menu = NO;
    [self pause];
    [self render:NO];
    NSPanel *panel = (__bridge NSPanel *)_panel;
    if (panel)
        [panel makeKeyWindow];
}
- (void)startFormForRetry {
    self.form = [@{
        @"kind" : @"retry",
        @"option" : @(-1),
        @"action" : @{ @"label" : @"重试", @"confirm" : @YES }
    } mutableCopy];
    _menu = NO;
    [self pause];
    [self render:NO];
    NSPanel *panel = (__bridge NSPanel *)_panel;
    if (panel)
        [panel makeKeyWindow];
}
- (void)startFormForClose:(NSDictionary *)item unread:(BOOL)unread {
    self.form = [@{
        @"kind" : @"close",
        @"unread" : @(unread),
        @"option" : @(-1),
        @"action" : @{ @"label" : @"结束等待", @"style" : @"danger", @"confirm" : @YES }
    } mutableCopy];
    _menu = NO;
    [self pause];
    [self render:NO];
    NSPanel *panel = (__bridge NSPanel *)_panel;
    if (panel)
        [panel makeKeyWindow];
}
- (void)cancelForm {
    self.form = nil;
    [self pause];
    [self render:NO];
}
- (void)sendAction:(NSDictionary *)action index:(NSUInteger)index option:(NSInteger)option comment:(NSString *)comment {
    NSDictionary *i = _front;
    if (!i || !action)
        return;
    NSMutableDictionary *event = [@{
        @"type" : @"action",
        @"id" : i[@"id"],
        @"revision" : i[@"revision"] ?: @"",
        @"index" : @(index)
    } mutableCopy];
    if ([action[@"options"] count])
        event[@"option"] = @(MAX(0, option));
    if ([action[@"comment"] boolValue])
        event[@"comment"] = comment ?: @"";
    [self send:event];
}
- (void)submitForm:(NSString *)text {
    if (!self.form)
        return;
    NSMutableDictionary *form = self.form;
    NSDictionary *action = form[@"action"];
    NSString *kind = form[@"kind"];
    NSInteger option = [form[@"option"] integerValue];
    if ([kind isEqual:@"action"]) {
        if ([action[@"options"] count] && option < 0)
            return;
        NSString *comment = [action[@"comment"] boolValue]
            ? (text.length ? text : (form[@"comment"] ?: @""))
            : nil;
        [self sendAction:action
                   index:[form[@"index"] unsignedIntegerValue]
                  option:option
                 comment:comment];
    } else if ([kind isEqual:@"retry"]) {
        NSDictionary *i = _front;
        if (i)
            [self send:@{@"type" : @"retry", @"id" : i[@"id"], @"revision" : i[@"revision"] ?: @""}];
    } else if ([kind isEqual:@"close"]) {
        NSDictionary *i = _front;
        if (i)
            [self send:@{@"type" : @"close", @"id" : i[@"id"], @"unread" : jsonBool([form[@"unread"] boolValue])}];
    }
    self.form = nil;
    [self pause];
    [self render:NO];
}
- (void)mute:(NSDictionary *)i {
    [self send:@{@"type" : @"mute", @"group" : i[@"group"], @"enabled" : jsonBool(![i[@"muted"] boolValue])}];
}
- (void)retry:(NSDictionary *)i {
    if (confirmSafe(@"重试原决定？", i[@"title"], @"重试", nil))
        [self send:@{@"type" : @"retry", @"id" : i[@"id"], @"revision" : i[@"revision"] ?: @""}];
}
- (void)invoke:(NSDictionary *)i action:(NSDictionary *)a {
    NSMutableDictionary *event = [@{
        @"type" : @"action",
        @"id" : i[@"id"],
        @"revision" : i[@"revision"] ?: @"",
        @"index" : a[@"index"]
    } mutableCopy];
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
        !confirmSafe([NSString stringWithFormat:@"确认%@：%@", a[@"label"], i[@"title"] ?: @""],
                     a[@"comment"] ? @"可填写批注；确认后发送给请求方。" : @"确认后结果会发送给请求方。",
                     a[@"label"], input.arrangedSubviews.count ? input : nil))
        return;
    if (options.numberOfItems)
        event[@"option"] = @(options.indexOfSelectedItem);
    if ([a[@"comment"] boolValue])
        event[@"comment"] = comment.stringValue;
    [self send:event];
}
@end

static void clicked(const void *context, int tag, const void *bytes, size_t length) {
    NSString *text = nil;
    if (bytes && length)
        text = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
    [(__bridge MDNApp *)context press:tag text:text];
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
