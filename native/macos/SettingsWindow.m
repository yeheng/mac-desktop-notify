#import "Windows.h"

@interface MDNSettingsForm : NSView
@end
@implementation MDNSettingsForm
- (BOOL)isFlipped {
    return YES;
}
@end
@interface MDNSettingsGroup : NSBox
@property NSInteger page;
@property(strong) NSTextField *heading;
@end
@implementation MDNSettingsGroup
- (void)viewDidChangeEffectiveAppearance {
    [super viewDidChangeEffectiveAppearance];
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self.fillColor = [NSColor.labelColor colorWithAlphaComponent:0.035];
        self.borderColor = [NSColor.labelColor colorWithAlphaComponent:0.085];
    }];
}
@end

@interface MDNSettingsWindow ()
@property(strong) NSPopUpButton *focus;
@property(strong) NSSearchField *settingsSearch;
@property(strong) NSView *form;
@property(strong) NSTableView *sidebar;
@property(strong) NSTextField *pageTitle;
@property(strong) NSMutableArray<MDNSettingsGroup *> *sections;
@property NSInteger page;
@property(strong) NSTextField *empty;
@property(strong) NSArray<NSTextField *> *metrics;
@property(strong) NSMutableArray<NSColorWell *> *wells;
@property(strong) NSMutableDictionary *draft;
@property(strong) NSTextField *dwell;
@property(strong) NSSlider *islandRadius;
@property(strong) NSTextField *radiusValue;
@property(strong) NSSwitch *useIsland, *follow, *login;
@property(strong) NSPopUpButton *position, *mirror, *sample;
@property(strong) NSSegmentedControl *theme;
@property(strong) NSSwitch *sound, *redact, *quiet;
@property(strong) NSTextField *start, *end, *width, *margin, *lines, *triggerWidth, *triggerHeight, *delay;
@end

@implementation MDNSettingsWindow
- (NSEvent *)handleKey:(NSEvent *)event {
    if ((event.modifierFlags & NSEventModifierFlagCommand) &&
        [event.charactersIgnoringModifiers.lowercaseString isEqual:@"f"]) {
        [self.window makeFirstResponder:_settingsSearch];
        return nil;
    }
    return event;
}
- (void)windowWillClose:(NSNotification *)n {
    [self restoreIslandRadius];
    for (NSColorWell *well in _wells)
        [well deactivate];
}
- (void)controlTextDidChange:(NSNotification *)n {
    [self filterSettings];
}
- (NSInteger)numberOfRowsInTableView:(NSTableView *)v {
    return self.settingsPages.count;
}
- (NSView *)tableView:(NSTableView *)v viewForTableColumn:(NSTableColumn *)col row:(NSInteger)row {
    return [self sidebarCell:row];
}
- (void)tableViewSelectionDidChange:(NSNotification *)n {
    if (_sidebar.selectedRow >= 0) {
        _page = _sidebar.selectedRow;
        _settingsSearch.stringValue = @"";
        [self filterSettings];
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
- (NSArray *)settingsPages {
    return @[ @"通用", @"通知", @"布局", @"灵动岛", @"外观", @"工具" ];
}
- (NSView *)sidebarCell:(NSInteger)index {
    NSString *name = self.settingsPages[index];
    NSString *symbol = @[
        @"gearshape.fill", @"bell.fill", @"rectangle.stack.fill", @"capsule.fill",
        @"paintbrush.fill",
        @"wrench.and.screwdriver.fill"
    ][index];
    NSColor *color = @[
        NSColor.systemGrayColor, NSColor.systemRedColor, NSColor.systemBlueColor, NSColor.systemTealColor,
        NSColor.systemIndigoColor, NSColor.systemOrangeColor
    ][index];
    NSTableCellView *cell = [[NSTableCellView alloc] initWithFrame:NSMakeRect(0, 0, 166, 32)];
    NSView *badge = [[NSView alloc] initWithFrame:NSMakeRect(2, 5, 22, 22)];
    badge.wantsLayer = YES;
    badge.layer.cornerRadius = 5;
    badge.layer.backgroundColor = color.CGColor;
    NSImageView *icon = [NSImageView imageViewWithImage:[NSImage imageWithSystemSymbolName:symbol
                                                                  accessibilityDescription:nil]];
    icon.contentTintColor = NSColor.whiteColor;
    icon.frame = NSMakeRect(3, 3, 16, 16);
    [badge addSubview:icon];
    [cell addSubview:badge];
    NSTextField *text = [NSTextField labelWithString:name];
    text.frame = NSMakeRect(32, 6, 134, 20);
    [cell addSubview:text];
    cell.textField = text;
    return cell;
}
- (void)section:(NSString *)name page:(NSInteger)page {
    NSTextField *heading = [NSTextField labelWithString:name];
    heading.font = [NSFont boldSystemFontOfSize:NSFont.systemFontSize];
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 260000
    if (@available(macOS 26.0, *))
        [heading setAccessibilityRole:NSAccessibilityHeadingRole];
#endif
    heading.frame = NSMakeRect(24, 0, 460, 20);
    heading.autoresizingMask = NSViewWidthSizable;
    [_form addSubview:heading];
    MDNSettingsGroup *box =
        [[MDNSettingsGroup alloc] initWithFrame:NSMakeRect(22, 0, NSWidth(_form.bounds) - 44, 44)];
    box.heading = heading;
    box.page = page;
    box.boxType = NSBoxCustom;
    box.titlePosition = NSNoTitle;
    box.contentViewMargins = NSZeroSize;
    box.cornerRadius = 10;
    box.borderWidth = 1;
    box.autoresizingMask = NSViewWidthSizable;
    [_form addSubview:box];
    [_sections addObject:box];
}
- (void)row:(NSString *)title controls:(NSArray<NSControl *> *)controls {
    [self row:title controls:controls note:nil];
}
- (void)row:(NSString *)title controls:(NSArray<NSControl *> *)controls note:(NSString *)note {
    MDNSettingsGroup *box = _sections.lastObject;
    CGFloat rowHeight = note ? 60 : 44;
    CGFloat width = NSWidth(box.contentView.bounds);
    NSView *row = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, width, rowHeight)];
    row.autoresizingMask = NSViewWidthSizable;
    CGFloat x = width - 14;
    NSString *keywords = title;
    for (NSControl *c in controls.reverseObjectEnumerator) {
        [c sizeToFit];
        NSSize size = c.frame.size;
        if ([c isKindOfClass:NSPopUpButton.class]) {
            size.width = MAX(128, size.width);
            keywords = [keywords
                stringByAppendingString:[((NSPopUpButton *)c).itemTitles componentsJoinedByString:@" "]];
        } else if ([c isKindOfClass:NSSegmentedControl.class]) {
            for (NSInteger i = 0; i < _theme.segmentCount; i++)
                keywords = [keywords stringByAppendingString:[_theme labelForSegment:i]];
        } else if ([c isKindOfClass:NSSlider.class]) {
            size.width = 160;
            [c setAccessibilityLabel:title];
        } else if ([c isKindOfClass:NSColorWell.class]) {
            size = NSMakeSize(46, 25);
            keywords = [keywords stringByAppendingString:c.toolTip];
        } else if ([c isKindOfClass:NSTextField.class]) {
            if (((NSTextField *)c).editable) {
                size = NSMakeSize(86, 24);
                keywords = [keywords stringByAppendingString:c.accessibilityLabel];
            } else if (c == _radiusValue) {
                size.width = 48;
            }
            ((NSTextField *)c).alignment = NSTextAlignmentRight;
        } else if ([c isKindOfClass:NSButton.class]) {
            keywords = [keywords stringByAppendingString:((NSButton *)c).title];
        }
        if ([c isKindOfClass:NSSwitch.class] || [c isKindOfClass:NSPopUpButton.class])
            [c setAccessibilityLabel:title];
        x -= size.width;
        c.frame = NSMakeRect(x, round((rowHeight - size.height) / 2), size.width, size.height);
        c.autoresizingMask = NSViewMinXMargin;
        [row addSubview:c];
        x -= 8;
    }
    NSTextField *label = [NSTextField labelWithString:title];
    label.frame = NSMakeRect(14, note ? 30 : 12, MAX(0, x - 14), 20);
    if (note) {
        NSTextField *subtitle = [NSTextField labelWithString:note];
        subtitle.font = [NSFont systemFontOfSize:12];
        subtitle.textColor = NSColor.secondaryLabelColor;
        subtitle.frame = NSMakeRect(14, 10, MAX(0, x - 14), 18);
        subtitle.autoresizingMask = NSViewWidthSizable;
        [row addSubview:subtitle];
        keywords = [keywords stringByAppendingString:note];
    }
    label.autoresizingMask = NSViewWidthSizable;
    [row addSubview:label];
    NSBox *line = [[NSBox alloc] initWithFrame:NSMakeRect(14, 0, width - 28, 1)];
    line.boxType = NSBoxSeparator;
    line.autoresizingMask = NSViewWidthSizable;
    [row addSubview:line];
    row.identifier = keywords;
    [box.contentView addSubview:row];
}
- (void)filterSettings {
    NSString *query =
        [_settingsSearch.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
    if (query.length)
        [_sidebar deselectAll:nil];
    else if (_sidebar.selectedRow != _page) {
        [_sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:_page] byExtendingSelection:NO];
        return;
    }
    NSUInteger matches = 0;
    CGFloat y = 10;
    for (MDNSettingsGroup *box in _sections) {
        NSString *category = self.settingsPages[box.page];
        NSString *group = [category stringByAppendingString:box.heading.stringValue];
        BOOL all = query.length ? [group localizedCaseInsensitiveContainsString:query] : box.page == _page;
        CGFloat height = 0;
        for (NSView *row in box.contentView.subviews) {
            row.hidden =
                !all && !(query.length && [row.identifier localizedCaseInsensitiveContainsString:query]);
            if (!row.hidden) {
                height += NSHeight(row.frame);
                matches++;
            }
        }
        box.hidden = box.heading.hidden = !height;
        if (!height)
            continue;
        [box.heading setFrameOrigin:NSMakePoint(24, y)];
        y += 26;
        box.frame = NSMakeRect(22, y, NSWidth(_form.bounds) - 44, height + 2);
        for (NSView *row in box.contentView.subviews) {
            if (row.hidden)
                continue;
            height -= NSHeight(row.frame);
            [row setFrameOrigin:NSMakePoint(0, height)];
            row.subviews.lastObject.hidden = !height;
        }
        y += NSHeight(box.frame) + 20;
    }
    _pageTitle.stringValue = query.length ? [NSString stringWithFormat:@"搜索结果（%lu）", (unsigned long)matches]
                                          : self.settingsPages[_page];
    _empty.hidden = matches > 0;
    [_form setFrameSize:NSMakeSize(NSWidth(_form.bounds), y)];
    [_form scrollPoint:NSZeroPoint];
}
- (void)showSettings {
    if (!self.window) {
        NSWindow *w = self.window = [self window:@"通知设置" width:790 height:610];
        w.styleMask |= NSWindowStyleMaskFullSizeContentView;
        w.titlebarAppearsTransparent = YES;
        w.titleVisibility = NSWindowTitleHidden;
        w.contentMinSize = NSMakeSize(740, 440);
        NSVisualEffectView *side = [NSVisualEffectView new];
        side.material = NSVisualEffectMaterialSidebar;
        side.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        [self place:side in:w frame:NSMakeRect(0, 0, 204, 610) mask:NSViewHeightSizable];
        self.settingsSearch = [[NSSearchField alloc] initWithFrame:NSMakeRect(14, 530, 176, 28)];
        _settingsSearch.placeholderString = @"搜索设置";
        [_settingsSearch setAccessibilityLabel:@"搜索设置"];
        _settingsSearch.delegate = self;
        _settingsSearch.autoresizingMask = NSViewMinYMargin;
        [side addSubview:_settingsSearch];
        NSScrollView *list = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 204, 516)];
        list.autoresizingMask = NSViewHeightSizable;
        list.drawsBackground = NO;
        list.automaticallyAdjustsContentInsets = NO;
        [side addSubview:list];
        self.sidebar = [[NSTableView alloc] initWithFrame:list.bounds];
        _sidebar.headerView = nil;
        _sidebar.style = NSTableViewStyleSourceList;
        _sidebar.backgroundColor = NSColor.clearColor;
        _sidebar.rowHeight = 32;
        _sidebar.intercellSpacing = NSMakeSize(0, 6);
        [_sidebar setAccessibilityLabel:@"设置分类"];
        [_sidebar addTableColumn:[[NSTableColumn alloc] initWithIdentifier:@"category"]];
        _sidebar.dataSource = self;
        _sidebar.delegate = self;
        list.documentView = _sidebar;
        [_sidebar sizeLastColumnToFit];
        NSBox *divider = [NSBox new];
        divider.boxType = NSBoxSeparator;
        [self place:divider in:w frame:NSMakeRect(204, 0, 1, 610) mask:NSViewHeightSizable];
        self.pageTitle = [NSTextField labelWithString:@""];
        _pageTitle.font = [NSFont boldSystemFontOfSize:22];
        [self place:_pageTitle in:w frame:NSMakeRect(227, 536, 541, 32) mask:NSViewMinYMargin | NSViewWidthSizable];
        NSScrollView *scroll = [NSScrollView new];
        scroll.hasVerticalScroller = YES;
        scroll.drawsBackground = NO;
        scroll.automaticallyAdjustsContentInsets = NO;
        [self place:scroll
                 in:w
              frame:NSMakeRect(205, 62, 585, 464)
               mask:NSViewWidthSizable | NSViewHeightSizable];
        self.form = [[MDNSettingsForm alloc] initWithFrame:scroll.contentView.bounds];
        _form.autoresizingMask = NSViewWidthSizable;
        scroll.documentView = _form;
        self.empty = [NSTextField labelWithString:@"没有匹配的设置，请尝试其他关键词"];
        _empty.alignment = NSTextAlignmentCenter;
        _empty.textColor = NSColor.secondaryLabelColor;
        [self place:_empty
                 in:w
              frame:NSMakeRect(205, 300, 585, 24)
               mask:NSViewWidthSizable | NSViewMinYMargin | NSViewMaxYMargin];
        self.sections = [NSMutableArray array];
        [self section:@"启动与显示" page:0];
        [self row:@"登录时启动"
            controls:@[ self.login = [NSSwitch new] ]
                note:@"登录 Mac 后自动在菜单栏运行。"];
        [self row:@"跟随指针所在屏幕"
            controls:@[ self.follow = [NSSwitch new] ]
                note:@"新通知会出现在鼠标指针所在的显示器上。"];
        [self section:@"隐私" page:0];
        [self row:@"录屏时隐藏内容"
            controls:@[ self.redact = [NSSwitch new] ]
                note:@"隐藏横幅和最近通知的内容，历史记录仍可查看。"];

        [self section:@"通知方式" page:1];
        [self row:@"通知模式"
            controls:@[ self.focus = [self popup:@[ @"日常", @"编程", @"专注", @"演示", @"安静" ]] ]];
        [self row:@"系统通知镜像"
            controls:@[ self.mirror = [self popup:@[ @"关闭", @"仅未展示时", @"始终" ]] ]
                note:@"将通知同时发送到 macOS 通知中心。"];
        [self row:@"播放提示音" controls:@[ self.sound = [NSSwitch new] ]];
        [self row:@"停留时间（秒）" controls:@[ self.dwell = [self field:@"停留秒数"] ]];
        [self section:@"定时静默" page:1];
        [self row:@"启用定时静默" controls:@[ self.quiet = [NSSwitch new] ]];
        [self row:@"静默时段"
            controls:@[ self.start = [self field:@"开始时间"], [NSTextField labelWithString:@"至"],
                        self.end = [self field:@"结束时间"] ]
                note:@"使用 24 小时制，可跨午夜。"];
        _start.placeholderString = @"22:00";
        _end.placeholderString = @"08:00";

        [self section:@"横幅布局" page:2];
        [self row:@"横幅位置"
            controls:@[ self.position =
                            [self popup:@[ @"右上", @"顶部居中", @"左上", @"右下", @"底部居中", @"左下" ]] ]];
        [self row:@"展开宽度（pt）" controls:@[ self.width = [self field:@"宽度"] ]
                note:@"灵动岛默认展开宽度为 540 pt。"];
        [self row:@"屏幕边距（pt）" controls:@[ self.margin = [self field:@"边距"] ]];
        [self row:@"正文行数" controls:@[ self.lines = [self field:@"正文行数"] ]];
        [self section:@"显示方式" page:3];
        [self row:@"使用灵动岛"
            controls:@[ self.useIsland = [NSSwitch new] ]
                note:@"在屏幕顶部居中显示，悬停可查看最近通知。"];
        self.islandRadius = [NSSlider sliderWithValue:32 minValue:0 maxValue:48 target:self
                                               action:@selector(changeIslandRadius)];
        _islandRadius.continuous = YES;
        self.radiusValue = [NSTextField labelWithString:@"32 pt"];
        [self row:@"灵动岛圆角" controls:@[ _islandRadius, _radiusValue ]];
        [self section:@"悬停触发" page:3];
        [self row:@"触发区域宽度（pt）" controls:@[ self.triggerWidth = [self field:@"触发区宽度"] ]];
        [self row:@"触发区域高度（pt）" controls:@[ self.triggerHeight = [self field:@"触发区高度"] ]];
        [self row:@"悬停延迟（毫秒）" controls:@[ self.delay = [self field:@"悬停延迟"] ]];

        [self section:@"横幅主题" page:4];
        self.theme = [NSSegmentedControl segmentedControlWithLabels:@[ @"跟随系统", @"浅色", @"深色" ]
                                                       trackingMode:NSSegmentSwitchTrackingSelectOne
                                                             target:nil
                                                             action:nil];
        [_theme setAccessibilityLabel:@"应用外观"];
        [self row:@"应用外观" controls:@[ _theme ]];
        self.metrics = @[
            [self field:@"字号"], [self field:@"圆角"], [self field:@"左右内边距"], [self field:@"不透明度"]
        ];
        [self row:@"字号（pt）" controls:@[ _metrics[0] ]];
        [self row:@"横幅圆角（pt）" controls:@[ _metrics[1] ]];
        [self row:@"左右内边距（pt）" controls:@[ _metrics[2] ]];
        [self row:@"不透明度（%）" controls:@[ _metrics[3] ]];
        [self section:@"横幅配色" page:4];
        self.wells = [NSMutableArray array];
        for (NSString *mode in @[ @"浅色", @"深色" ]) {
            NSMutableArray *group = [NSMutableArray array];
            for (NSString *key in @[ @"背景", @"标题", @"正文", @"进度" ]) {
                NSColorWell *well = [NSColorWell new];
                well.target = self;
                well.action = @selector(changeProfileColor:);
                well.toolTip = [mode stringByAppendingString:key];
                [well setAccessibilityLabel:well.toolTip];
                [group addObject:[NSTextField labelWithString:key]];
                [group addObject:well];
                [_wells addObject:well];
            }
            [self row:mode controls:group];
        }
        [self row:@"横幅样式"
            controls:@[ [self button:@"恢复横幅默认主题" action:@selector(resetProfile)] ]];
        [self section:@"通知测试" page:5];
        [self row:@"测试通知类型"
            controls:@[
                self.sample = [self popup:@[ @"普通", @"长文", @"进度", @"审批", @"选项" ]],
                [self button:@"发送测试" action:@selector(test)]
            ]
                note:@"测试通知会写入历史记录。"];
        [self section:@"开发工具" page:5];
        [self row:@"命令行工具"
            controls:@[ [self button:@"安装 mdn" action:@selector(installCli)] ]
                note:@"将 mdn 安装到 ~/.local/bin。"];
        NSBox *footer = [NSBox new];
        footer.boxType = NSBoxSeparator;
        [self place:footer in:w frame:NSMakeRect(227, 60, 541, 1) mask:NSViewWidthSizable];
        [self place:[self button:@"撤销修改" action:@selector(loadSettings)]
                 in:w
              frame:NSMakeRect(225, 14, 110, 32)
               mask:NSViewNotSizable];
        NSButton *save = [self button:@"保存" action:@selector(save)];
        save.keyEquivalent = @"\r";
        [self place:save in:w frame:NSMakeRect(672, 14, 98, 32) mask:NSViewMinXMargin];
    }
    if (!self.window.visible) {
        _settingsSearch.stringValue = @"";
        [self filterSettings];
        [self loadSettings];
    }
    [self show:self.window];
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
    for (MDNSettingsGroup *box in _sections)
        if ([field isDescendantOf:box])
            _page = box.page;
    _settingsSearch.stringValue = @"";
    [self filterSettings];
    [field scrollRectToVisible:field.bounds];
    [self.window makeFirstResponder:field];
    NSAlert *alert = [NSAlert new];
    alert.messageText = [NSString stringWithFormat:@"请检查%@", field.accessibilityLabel];
    alert.informativeText = hint;
    [alert beginSheetModalForWindow:self.window completionHandler:nil];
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
- (void)applyIslandRadius:(NSInteger)radius {
    _islandRadius.integerValue = radius;
    _radiusValue.stringValue = [NSString stringWithFormat:@"%ld pt", (long)radius];
    [self.host previewRadius:radius];
}
- (void)restoreIslandRadius {
    [self applyIslandRadius:[(self.host.settings[@"toast"][@"islandRadius"] ?: @32) integerValue]];
}
- (void)changeIslandRadius {
    [self applyIslandRadius:lround(_islandRadius.doubleValue)];
}
- (void)loadSettings {
    [self restoreIslandRadius];
    NSDictionary *settings = self.host.settings;
    if (!self.window || !settings)
        return;
    [self loadProfile:self.host.profile];
    NSDictionary *quiet = settings[@"quiet"], *toast = settings[@"toast"];
    _useIsland.state = [toast[@"backend"] isEqual:@"island"];
    _follow.state = [settings[@"follow"] boolValue];
    _login.state = [settings[@"login"] boolValue];
    _dwell.doubleValue = [settings[@"dwell"] doubleValue];
    _sound.state = [settings[@"sound"] boolValue];
    _redact.state = [settings[@"redact"] boolValue];
    _quiet.state = [quiet[@"enabled"] boolValue];
    _start.stringValue = quiet[@"start"] ?: @"22:00";
    _end.stringValue = quiet[@"end"] ?: @"08:00";
    _width.doubleValue = [toast[@"width"] doubleValue];
    _margin.doubleValue = [toast[@"margin"] doubleValue];
    _lines.integerValue = [toast[@"bodyMaxLines"] integerValue];
    _triggerWidth.integerValue = [toast[@"islandTriggerWidth"] integerValue];
    _triggerHeight.integerValue = [toast[@"islandTriggerHeight"] integerValue];
    _delay.integerValue = [toast[@"islandTriggerDelayMs"] integerValue];
    [_focus selectItemAtIndex:[self.modes indexOfObject:settings[@"focus"]]];
    _theme.selectedSegment = [self.themes indexOfObject:settings[@"theme"]];
    [_position selectItemAtIndex:[self.positions indexOfObject:settings[@"position"] ?: @"topRight"]];
    [_mirror selectItemAtIndex:[self.mirrors indexOfObject:settings[@"mirror"] ?: @"off"]];
}
- (void)installCli {
    [self.host send:@{@"type" : @"installCli"}];
}
- (void)test {
    [self.host send:@{
        @"type" : @"test",
        @"kind" : @[ @"plain", @"long", @"progress", @"approval", @"choice" ][_sample.indexOfSelectedItem]
    }];
}
- (void)save {
    if (![self validateSettings])
        return;
    [self.host send:@{
        @"type" : @"configure",
        @"profile" : _draft,
        @"focus" : self.modes[_focus.indexOfSelectedItem],
        @"dwell" : @(_dwell.doubleValue),
        @"island" : jsonBool(_useIsland.state == 1),
        @"follow" : jsonBool(_follow.state == 1),
        @"login" : jsonBool(_login.state == 1),
        @"sound" : jsonBool(_sound.state == 1),
        @"redact" : jsonBool(_redact.state == 1),
        @"theme" : self.themes[_theme.selectedSegment],
        @"position" : self.positions[_position.indexOfSelectedItem],
        @"mirror" : self.mirrors[_mirror.indexOfSelectedItem],
        @"quiet" : @{
            @"enabled" : jsonBool(_quiet.state == 1),
            @"start" : _start.stringValue,
            @"end" : _end.stringValue
        },
        @"width" : @(_width.doubleValue),
        @"margin" : @(_margin.doubleValue),
        @"lines" : @(MAX(1, _lines.integerValue)),
        @"islandRadius" : @(_islandRadius.integerValue),
        @"trigger" : @[
            @(MAX(0, _triggerWidth.integerValue)), @(MAX(0, _triggerHeight.integerValue)),
            @(MAX(0, _delay.integerValue))
        ]
    }];
}
@end
