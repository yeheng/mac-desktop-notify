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
@property(copy) NSString *sectionName;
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

static NSColor *MDNPreviewColor(id value, NSInteger index, BOOL dark) {
    NSColor *color = mdn_color(value);
    if (color)
        return color;
    switch (index) {
    case 0: return dark ? [NSColor colorWithWhite:0.16 alpha:1] : NSColor.whiteColor;
    case 1: return dark ? NSColor.whiteColor : NSColor.blackColor;
    case 2: return dark ? [NSColor colorWithWhite:0.84 alpha:1] : [NSColor colorWithWhite:0.12 alpha:1];
    default: return NSColor.controlAccentColor;
    }
}

// 设置页里的草稿预览：只读当前控件值，不写配置、不进历史。
@interface MDNPreviewView : NSView
@property NSInteger mode, sample, theme, lines, position, displayMode;
@property(strong) NSDictionary *draft;
@property CGFloat width, fontSize, radius, padding, opacity, islandRadius, margin;
@end
@implementation MDNPreviewView
- (BOOL)isFlipped { return YES; }
- (BOOL)isDark {
    if (_theme == 2)
        return YES;
    if (_theme == 1)
        return NO;
    return [[self.effectiveAppearance
        bestMatchFromAppearancesWithNames:@[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ]]
        isEqual:NSAppearanceNameDarkAqua];
}
- (NSColor *)colorAt:(NSInteger)index dark:(BOOL)dark {
    NSArray *list = _draft[dark ? @"dark" : @"light"];
    id value = [list isKindOfClass:NSArray.class] && list.count > (NSUInteger)index ? list[index] : nil;
    return MDNPreviewColor(value, index, dark);
}
- (NSArray<NSArray<NSString *> *> *)samples {
    return @[
        @[ @"构建完成", @"42 个用例全部通过，用时 18 秒。", @"BuildKit", @"" ],
        @[ @"构建失败", @"3 个用例失败：登录重定向、空邮箱校验、令牌刷新。点开查看完整日志与失败堆栈。", @"BuildKit", @"" ],
        @[ @"正在上传构建产物", @"42.6 MB / 62.8 MB · 68%", @"BuildKit", @"68%" ],
        @[ @"部署 v2.8 到生产环境？", @"发布窗口 22:00–23:00，回滚预案已确认。", @"ReleaseBot", @"" ]
    ];
}
- (void)drawText:(NSString *)text
              in:(NSRect)rect
            font:(NSFont *)font
           color:(NSColor *)color
       alignment:(NSTextAlignment)alignment {
    NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
    style.lineBreakMode = NSLineBreakByTruncatingTail;
    style.alignment = alignment;
    [text drawWithRect:rect
               options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingTruncatesLastVisibleLine
            attributes:@{
                NSFontAttributeName : font,
                NSForegroundColorAttributeName : color,
                NSParagraphStyleAttributeName : style
            }];
}
- (void)drawText:(NSString *)text in:(NSRect)rect font:(NSFont *)font color:(NSColor *)color {
    [self drawText:text in:rect font:font color:color alignment:NSTextAlignmentLeft];
}
- (void)drawPill:(NSRect)rect fill:(NSColor *)fill text:(NSString *)text color:(NSColor *)color {
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:rect
                                                         xRadius:MIN(14, NSHeight(rect) / 2)
                                                         yRadius:MIN(14, NSHeight(rect) / 2)];
    [fill setFill];
    [path fill];
    [self drawText:text
                in:NSInsetRect(rect, 8, 0)
              font:[NSFont systemFontOfSize:12 weight:NSFontWeightSemibold]
             color:color
         alignment:NSTextAlignmentCenter];
}
- (void)drawRect:(NSRect)dirty {
    [super drawRect:dirty];
    NSRect bounds = self.bounds;
    NSBezierPath *box = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(bounds, 1, 1)
                                                        xRadius:10
                                                        yRadius:10];
    [[NSColor.labelColor colorWithAlphaComponent:0.03] setFill];
    [box fill];
    [[NSColor.labelColor colorWithAlphaComponent:0.08] setStroke];
    box.lineWidth = 1;
    [box stroke];
    NSRect area = NSInsetRect(bounds, 14, 10);
    BOOL dark = [self isDark];
    if (_mode == 2) {
        if (_displayMode == 2)
            [self drawTrayWindow:area dark:dark];
        else if (_displayMode == 0)
            [self drawBanner:area dark:dark];
        else
            [self drawIsland:area dark:dark];
    }
    else if (_mode == 1)
        [self drawLayout:area dark:dark];
    else
        [self drawBanner:area dark:dark];
}
- (void)drawBanner:(NSRect)area dark:(BOOL)dark {
    NSArray<NSArray<NSString *> *> *samples = self.samples;
    NSArray<NSString *> *sample = samples[MIN(MAX(_sample, 0), 3)];
    CGFloat fs = _fontSize > 0 ? _fontSize : 13;
    CGFloat pad = _padding > 0 ? _padding : 16;
    CGFloat radius = _radius > 0 ? _radius : 18;
    [self drawText:[NSString stringWithFormat:@"横幅外观预览 · 宽 %.0f pt · 仅作用于横幅", _width]
                in:NSMakeRect(NSMinX(area), 0, NSWidth(area), 16)
              font:[NSFont systemFontOfSize:11]
             color:NSColor.secondaryLabelColor];
    NSInteger maxLines = MIN(MAX(1, _lines), 3);
    CGFloat titleH = ceil(fs * 1.4) + 2;
    CGFloat bodyH = maxLines * ceil(fs * 1.45);
    CGFloat cardH = 14 + titleH + 4 + bodyH + 10 + 18 + 10 + (_sample == 2 ? 8 : 0) +
                    (_sample == 3 ? 40 : 0);
    CGFloat cardW = MIN(MAX(260, _width), NSWidth(area) - 8);
    NSRect card = NSMakeRect(round(NSMidX(area) - cardW / 2), 20, cardW, cardH);
    CGFloat r = MIN(radius, cardH / 2);
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:card xRadius:r yRadius:r];
    NSColor *background = [self colorAt:0 dark:dark];
    CGFloat alpha = _opacity > 0 ? MIN(1, _opacity / 100.0) : 1;
    [[background colorWithAlphaComponent:alpha] setFill];
    [path fill];
    [[NSColor.labelColor colorWithAlphaComponent:0.10] setStroke];
    path.lineWidth = 1;
    [path stroke];
    CGFloat x = NSMinX(card) + pad;
    CGFloat w = NSWidth(card) - 2 * pad;
    CGFloat y = NSMinY(card) + 12;
    [self drawText:sample[0]
                in:NSMakeRect(x, y, w, titleH)
              font:[NSFont systemFontOfSize:fs + 1 weight:NSFontWeightSemibold]
             color:[self colorAt:1 dark:dark]];
    y += titleH + 2;
    [self drawText:sample[1]
                in:NSMakeRect(x, y, w, bodyH)
              font:[NSFont systemFontOfSize:fs]
             color:[[self colorAt:2 dark:dark] colorWithAlphaComponent:0.84]];
    y += bodyH + 8;
    [self drawText:sample[2]
                in:NSMakeRect(x, y, w * 0.55, 18)
              font:[NSFont systemFontOfSize:11]
             color:[[self colorAt:2 dark:dark] colorWithAlphaComponent:0.68]];
    [self drawText:(_sample == 2 ? sample[3] : @"刚刚")
                in:NSMakeRect(NSMaxX(card) - pad - 64, y, 64, 18)
              font:[NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightRegular]
             color:[[self colorAt:2 dark:dark] colorWithAlphaComponent:0.74]
         alignment:NSTextAlignmentRight];
    y += 22;
    if (_sample == 2) {
        NSRect track = NSMakeRect(x, y, w, 5);
        [[NSColor.labelColor colorWithAlphaComponent:0.11] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:track xRadius:2.5 yRadius:2.5] fill];
        NSRect fill = NSMakeRect(x, y, w * 0.68, 5);
        [[self colorAt:3 dark:dark] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:fill xRadius:2.5 yRadius:2.5] fill];
        y += 10;
    }
    if (_sample == 3) {
        CGFloat gap = 8;
        CGFloat buttonW = (w - gap) / 2;
        [self drawPill:NSMakeRect(x, y, buttonW, 28)
                  fill:[self colorAt:3 dark:dark]
                  text:@"批准 · 灰度 10%"
                 color:NSColor.whiteColor];
        NSColor *secondary = dark ? [NSColor colorWithWhite:0.16 alpha:1] : [NSColor whiteColor];
        NSColor *ink = dark ? [NSColor colorWithSRGBRed:1 green:0.49 blue:0.46 alpha:1]
                            : [NSColor colorWithSRGBRed:0.73 green:0.12 blue:0.14 alpha:1];
        [self drawPill:NSMakeRect(x + buttonW + gap, y, buttonW, 28)
                  fill:secondary
                  text:@"拒绝"
                 color:ink];
    }
}
- (void)drawLayout:(NSRect)area dark:(BOOL)dark {
    NSArray<NSString *> *positions = @[ @"右上", @"顶部居中", @"左上", @"右下", @"底部居中", @"左下" ];
    NSInteger position = MIN(MAX(_position, 0), 5);
    [self drawText:[NSString
                       stringWithFormat:@"横幅布局预览 · %@ · 宽 %.0f pt · 边距 %.0f pt · 正文 %ld 行",
                                        positions[position], _width, _margin, (long)MAX(1, _lines)]
                in:NSMakeRect(NSMinX(area), 0, NSWidth(area), 16)
              font:[NSFont systemFontOfSize:11]
             color:NSColor.secondaryLabelColor];
    NSRect screen = NSMakeRect(NSMinX(area) + 4, 20, NSWidth(area) - 8, NSHeight(area) - 26);
    NSBezierPath *frame = [NSBezierPath bezierPathWithRoundedRect:screen xRadius:10 yRadius:10];
    [[NSColor.labelColor colorWithAlphaComponent:0.04] setFill];
    [frame fill];
    [[NSColor.labelColor colorWithAlphaComponent:0.10] setStroke];
    frame.lineWidth = 1;
    [frame stroke];
    CGFloat scale = NSWidth(screen) / 1000.0;
    CGFloat cardW = MIN(NSWidth(screen) - 24, MAX(120, _width * scale));
    NSInteger rows = MIN(MAX(_lines, 1), 3);
    CGFloat cardH = 12 + rows * 13 + 10;
    CGFloat gap = MAX(4, _margin * scale);
    CGFloat x = position == 0 || position == 3 ? NSMaxX(screen) - gap - cardW
                : position == 1 || position == 4 ? round(NSMidX(screen) - cardW / 2)
                                                  : NSMinX(screen) + gap;
    CGFloat y = position <= 2 ? NSMinY(screen) + gap : NSMaxY(screen) - gap - cardH;
    NSRect card = NSMakeRect(x, y, cardW, cardH);
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:card xRadius:7 yRadius:7];
    [[self colorAt:0 dark:dark] setFill];
    [path fill];
    [[NSColor.labelColor colorWithAlphaComponent:0.12] setStroke];
    path.lineWidth = 1;
    [path stroke];
    CGFloat fs = MAX(10, MIN(13, _fontSize > 0 ? _fontSize : 13)) - 1;
    [self drawText:@"构建完成"
                in:NSMakeRect(x + 10, y + 7, cardW - 20, 15)
              font:[NSFont systemFontOfSize:fs weight:NSFontWeightSemibold]
             color:[self colorAt:1 dark:dark]];
    for (NSInteger i = 0; i < rows; i++) {
        NSString *line = i == 0 ? @"42 个用例全部通过，用时 18 秒。" : @"点开查看完整日志";
        [self drawText:line
                    in:NSMakeRect(x + 10, y + 22 + i * 13, cardW - 20, 12)
                  font:[NSFont systemFontOfSize:9]
                 color:[[self colorAt:2 dark:dark] colorWithAlphaComponent:0.72]];
    }
}
- (void)drawTrayWindow:(NSRect)area dark:(BOOL)dark {
    NSArray<NSArray<NSString *> *> *samples = self.samples;
    NSArray<NSString *> *sample = samples[MIN(MAX(_sample, 0), 3)];
    [self drawText:@"托盘气泡预览 · 从菜单栏图标下方弹出" 
                in:NSMakeRect(NSMinX(area), 0, NSWidth(area), 16)
              font:[NSFont systemFontOfSize:11]
             color:NSColor.secondaryLabelColor];
    NSRect bar = NSMakeRect(NSMinX(area) + 4, 22, NSWidth(area) - 8, 22);
    NSBezierPath *barPath = [NSBezierPath bezierPathWithRoundedRect:bar xRadius:7 yRadius:7];
    [[NSColor.labelColor colorWithAlphaComponent:0.06] setFill];
    [barPath fill];
    [self drawText:@"菜单栏"
                in:NSMakeRect(NSMinX(bar) + 10, NSMinY(bar) + 3, 80, 16)
              font:[NSFont systemFontOfSize:11]
             color:NSColor.secondaryLabelColor];
    NSRect trayIcon = NSMakeRect(NSMaxX(bar) - 26, NSMinY(bar) + 3, 16, 16);
    [NSColor.controlAccentColor setFill];
    [[NSBezierPath bezierPathWithOvalInRect:trayIcon] fill];
    [self drawPill:NSMakeRect(NSMaxX(bar) - 42, NSMinY(bar) + 2, 12, 18)
              fill:[NSColor colorWithWhite:0.5 alpha:0.25]
              text:@"‣"
             color:NSColor.labelColor];
    CGFloat cardW = MIN(300, NSWidth(area) - 56);
    CGFloat cardX = MAX(NSMinX(area) + 20, MIN(NSMidX(trayIcon) - cardW / 2, NSMaxX(area) - 20 - cardW));
    NSRect card = NSMakeRect(round(cardX), NSMinY(bar) + 30, cardW, 122);
    NSBezierPath *shadow = [NSBezierPath bezierPathWithRoundedRect:NSOffsetRect(card, 0, 3)
                                                           xRadius:12
                                                           yRadius:12];
    [[NSColor.blackColor colorWithAlphaComponent:0.10] setFill];
    [shadow fill];
    NSBezierPath *box = [NSBezierPath bezierPathWithRoundedRect:card xRadius:12 yRadius:12];
    [[self colorAt:0 dark:dark] setFill];
    [box fill];
    [[NSColor.labelColor colorWithAlphaComponent:0.12] setStroke];
    box.lineWidth = 1;
    [box stroke];
    CGFloat tipX = MIN(MAX(NSMidX(trayIcon), NSMinX(card) + 20), NSMaxX(card) - 20);
    NSBezierPath *tail = [NSBezierPath bezierPath];
    [tail moveToPoint:NSMakePoint(tipX - 8, NSMinY(card))];
    [tail lineToPoint:NSMakePoint(tipX, NSMinY(card) - 8)];
    [tail lineToPoint:NSMakePoint(tipX + 8, NSMinY(card))];
    [tail closePath];
    [[self colorAt:0 dark:dark] setFill];
    [tail fill];
    CGFloat x = NSMinX(card) + 16, width = NSWidth(card) - 32;
    [self drawText:([sample[2] length] ? sample[2] : @"通知中心")
                in:NSMakeRect(x, NSMinY(card) + 12, width * 0.6, 16)
              font:[NSFont systemFontOfSize:11]
             color:[self colorAt:2 dark:dark]];
    [self drawText:(_sample == 2 ? sample[3] : @"刚刚")
                in:NSMakeRect(NSMaxX(card) - 16 - 54, NSMinY(card) + 12, 54, 16)
              font:[NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightRegular]
             color:[self colorAt:2 dark:dark]
         alignment:NSTextAlignmentRight];
    [self drawText:sample[0]
                in:NSMakeRect(x, NSMinY(card) + 34, width, 20)
              font:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold]
             color:[self colorAt:1 dark:dark]];
    [self drawText:sample[1]
                in:NSMakeRect(x, NSMinY(card) + 58, width, 18)
              font:[NSFont systemFontOfSize:12]
             color:[self colorAt:2 dark:dark]];
    if (_sample == 2) {
        NSRect track = NSMakeRect(x, NSMaxY(card) - 20, width, 5);
        [[NSColor.labelColor colorWithAlphaComponent:0.12] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:track xRadius:2.5 yRadius:2.5] fill];
        [NSColor.controlAccentColor setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x, NSMinY(track), width * 0.68, 5)
                                        xRadius:2.5
                                        yRadius:2.5] fill];
    } else if (_sample == 3) {
        [self drawPill:NSMakeRect(x, NSMaxY(card) - 32, 80, 22)
                  fill:NSColor.controlAccentColor
                  text:@"批准…"
                 color:NSColor.whiteColor];
        [self drawPill:NSMakeRect(x + 88, NSMaxY(card) - 32, 80, 22)
                  fill:[NSColor.labelColor colorWithAlphaComponent:0.08]
                  text:@"拒绝…"
                 color:[NSColor.controlAccentColor colorWithAlphaComponent:0.9]];
    }
}
- (void)drawIsland:(NSRect)area dark:(BOOL)dark {
    NSArray<NSArray<NSString *> *> *samples = self.samples;
    NSArray<NSString *> *sample = samples[MIN(MAX(_sample, 0), 3)];
    [self drawText:[NSString stringWithFormat:@"灵动岛预览 · 圆角 %.0f pt（0–48，默认 32）", _islandRadius]
                in:NSMakeRect(NSMinX(area), 0, NSWidth(area), 16)
              font:[NSFont systemFontOfSize:11]
             color:NSColor.secondaryLabelColor];
    NSRect screen = NSMakeRect(NSMinX(area) + 4, 22, NSWidth(area) - 8, NSHeight(area) - 30);
    NSBezierPath *frame = [NSBezierPath bezierPathWithRoundedRect:screen xRadius:10 yRadius:10];
    [[NSColor.labelColor colorWithAlphaComponent:0.05] setFill];
    [frame fill];
    [[NSColor.labelColor colorWithAlphaComponent:0.10] setStroke];
    frame.lineWidth = 1;
    [frame stroke];
    CGFloat w = MIN(440, NSWidth(screen) - 48);
    CGFloat h = 92;
    NSRect island = NSMakeRect(round(NSMidX(screen) - w / 2), NSMinY(screen), w, h);
    CGFloat r = MIN(_islandRadius, h / 2);
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:island xRadius:r yRadius:r];
    [[NSColor blackColor] setFill];
    [path fill];
    CGFloat x = NSMinX(island) + 22, width = NSWidth(island) - 44;
    [self drawText:sample[2]
                in:NSMakeRect(x, NSMinY(island) + 10, width * 0.6, 16)
              font:[NSFont systemFontOfSize:11 weight:NSFontWeightMedium]
             color:[NSColor colorWithWhite:0.62 alpha:1]];
    [self drawText:(_sample == 2 ? sample[3] : @"刚刚")
                in:NSMakeRect(NSMaxX(island) - 22 - 56, NSMinY(island) + 10, 56, 16)
              font:[NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightRegular]
             color:[NSColor colorWithWhite:0.62 alpha:1]
         alignment:NSTextAlignmentRight];
    [self drawText:sample[0]
                in:NSMakeRect(x, NSMinY(island) + 30, width, 20)
              font:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold]
             color:NSColor.whiteColor];
    [self drawText:sample[1]
                in:NSMakeRect(x, NSMinY(island) + 52, width, 18)
              font:[NSFont systemFontOfSize:12]
             color:[NSColor colorWithWhite:0.84 alpha:1]];
    if (_sample == 2 || _sample == 3) {
        CGFloat y = NSMinY(island) + h - 24;
        NSColor *accent = [NSColor colorWithSRGBRed:0.33 green:0.90 blue:0.78 alpha:1];
        if (_sample == 2) {
            NSRect track = NSMakeRect(x, y, width, 5);
            [[NSColor colorWithWhite:1 alpha:0.14] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:track xRadius:2.5 yRadius:2.5] fill];
            [[NSColor colorWithSRGBRed:0.33 green:0.90 blue:0.78 alpha:1] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x, y, width * 0.68, 5)
                                            xRadius:2.5
                                            yRadius:2.5] fill];
        } else {
            CGFloat gap = 8, buttonW = (width - gap) / 2;
            [self drawPill:NSMakeRect(x, y - 4, buttonW, 24)
                      fill:NSColor.whiteColor
                      text:@"批准…"
                     color:NSColor.blackColor];
            [self drawPill:NSMakeRect(x + buttonW + gap, y - 4, buttonW, 24)
                      fill:[NSColor colorWithWhite:1 alpha:0.14]
                      text:@"拒绝…"
                     color:accent];
        }
    }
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
@property(strong) NSSwitch *follow, *login;
@property(strong) NSPopUpButton *position, *mirror, *sample, *displayMode;
@property(strong) NSSegmentedControl *theme;
@property(strong) NSSwitch *sound, *redact, *quiet;
@property(strong) NSTextField *start, *end, *width, *margin, *lines, *triggerWidth, *triggerHeight, *delay;
@property(strong) NSTextField *statusLabel;
@property(strong) NSButton *saveButton, *undoButton;
@property(strong) MDNPreviewView *bannerPreview, *layoutPreview, *islandPreview;
@property(strong) NSMutableArray<NSPopUpButton *> *previewSamples;
@property(strong) NSString *baseline;
@property NSInteger previewSample;
@property BOOL dirty, saving, savedFlash, errorShown, allowClose;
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
    if (n.object == _settingsSearch) {
        [self filterSettings];
        return;
    }
    [self edited];
}
- (void)edited {
    _savedFlash = NO;
    _errorShown = NO;
    [self updateDirty];
    [self refreshPreview];
}
- (void)controlChanged:(id)sender {
    if (sender == _settingsSearch)
        return;
    [self edited];
}
- (void)showStatus:(NSString *)text color:(NSColor *)color {
    _statusLabel.stringValue = text ?: @"";
    _statusLabel.textColor = color ?: NSColor.secondaryLabelColor;
}
- (NSString *)snapshot {
    NSMutableArray *parts = [NSMutableArray array];
    NSMutableArray *values = [NSMutableArray arrayWithArray:@[
        _draft[@"light"] ?: NSNull.null, _draft[@"dark"] ?: NSNull.null,
        _metrics[0].stringValue ?: @"", _metrics[1].stringValue ?: @"",
        _metrics[2].stringValue ?: @"", _metrics[3].stringValue ?: @"",
        @(_focus.indexOfSelectedItem), _dwell.stringValue ?: @"",
        @(_displayMode.indexOfSelectedItem), @(_follow.state), @(_login.state), @(_sound.state),
        @(_redact.state), @(_quiet.state), _start.stringValue ?: @"", _end.stringValue ?: @"",
        @(_theme.selectedSegment), @(_position.indexOfSelectedItem),
        @(_mirror.indexOfSelectedItem), _width.stringValue ?: @"", _margin.stringValue ?: @"",
        _lines.stringValue ?: @"", @(_islandRadius.integerValue), _triggerWidth.stringValue ?: @"",
        _triggerHeight.stringValue ?: @"", _delay.stringValue ?: @""
    ]];
    for (id value in values)
        [parts addObject:[value description] ?: @""];
    return [parts componentsJoinedByString:@"\x1f"];
}
- (void)updateDirty {
    if (!_saveButton)
        return;
    _dirty = _baseline.length > 0 && ![[self snapshot] isEqualToString:_baseline];
    _saveButton.enabled = _dirty && !_saving;
    _undoButton.enabled = _dirty && !_saving;
    if (_saving || _errorShown)
        return;
    if (_dirty) {
        [self showStatus:@"未保存修改" color:NSColor.secondaryLabelColor];
    } else if (_savedFlash) {
        [self showStatus:@"已保存" color:NSColor.secondaryLabelColor];
    } else {
        [self showStatus:@"" color:NSColor.secondaryLabelColor];
    }
}
- (void)refreshPreview {
    if (!_bannerPreview)
        return;
    NSArray<MDNPreviewView *> *views = @[ _bannerPreview, _layoutPreview, _islandPreview ];
    for (MDNPreviewView *view in views) {
        view.draft = _draft;
        view.sample = _previewSample;
        view.theme = _theme.selectedSegment;
        view.width = _width.stringValue.length && _width.stringValue.doubleValue > 0
                         ? _width.stringValue.doubleValue
                         : 356;
        view.margin = _margin.stringValue.length ? _margin.stringValue.doubleValue : 12;
        view.lines = MAX(1, _lines.integerValue ?: 2);
        view.position = _position.indexOfSelectedItem;
        NSString *fontSize = _metrics[0].stringValue;
        NSString *radius = _metrics[1].stringValue;
        NSString *padding = _metrics[2].stringValue;
        NSString *opacity = _metrics[3].stringValue;
        view.fontSize = fontSize.length ? fontSize.doubleValue : 13;
        view.radius = radius.length ? radius.doubleValue : 18;
        view.padding = padding.length ? padding.doubleValue : 16;
        view.opacity = opacity.length ? opacity.doubleValue : 100;
        view.islandRadius = _islandRadius.integerValue;
        view.displayMode = _displayMode.indexOfSelectedItem;
        [view setNeedsDisplay:YES];
    }
}
- (void)changeSample:(NSPopUpButton *)sender {
    _previewSample = sender.indexOfSelectedItem;
    for (NSPopUpButton *popup in _previewSamples)
        [popup selectItemAtIndex:_previewSample];
    [self refreshPreview];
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
    return field;
}
- (NSArray *)settingsPages {
    return @[ @"通用", @"通知", @"布局", @"显示方式", @"外观", @"工具" ];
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
    box.sectionName = name;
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
        if (([c isKindOfClass:NSSwitch.class] || [c isKindOfClass:NSPopUpButton.class] ||
             [c isKindOfClass:NSSegmentedControl.class]) &&
            !c.target) {
            c.target = self;
            c.action = @selector(controlChanged:);
        } else if ([c isKindOfClass:NSTextField.class] && ((NSTextField *)c).isEditable) {
            ((NSTextField *)c).delegate = self;
        }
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
- (void)previewRow:(NSView *)view height:(CGFloat)height keywords:(NSString *)keywords {
    MDNSettingsGroup *box = _sections.lastObject;
    CGFloat width = NSWidth(box.contentView.bounds);
    NSView *row = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, width, height)];
    row.autoresizingMask = NSViewWidthSizable;
    view.frame = NSMakeRect(8, 6, width - 16, height - 12);
    view.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [row addSubview:view];
    NSBox *line = [[NSBox alloc] initWithFrame:NSMakeRect(14, 0, width - 28, 1)];
    line.boxType = NSBoxSeparator;
    line.autoresizingMask = NSViewWidthSizable;
    [row addSubview:line];
    row.identifier = keywords;
    [box.contentView addSubview:row];
}
- (NSPopUpButton *)previewSamplePopup {
    NSPopUpButton *popup =
        [self popup:@[ @"普通", @"长文", @"进度", @"审批" ]];
    [popup selectItemAtIndex:_previewSample];
    popup.target = self;
    popup.action = @selector(changeSample:);
    [_previewSamples addObject:popup];
    return popup;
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
        box.heading.stringValue = query.length
            ? [NSString stringWithFormat:@"%@ · %@", category, box.sectionName]
            : box.sectionName;
        NSString *group = [category stringByAppendingString:box.sectionName];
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
        self.previewSamples = [NSMutableArray array];
        self.bannerPreview = [[MDNPreviewView alloc] initWithFrame:NSZeroRect];
        _bannerPreview.mode = 0;
        self.layoutPreview = [[MDNPreviewView alloc] initWithFrame:NSZeroRect];
        _layoutPreview.mode = 1;
        self.islandPreview = [[MDNPreviewView alloc] initWithFrame:NSZeroRect];
        _islandPreview.mode = 2;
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
            controls:@[ self.focus = [self popup:@[ @"日常", @"编程", @"专注", @"演示", @"安静" ]] ]
                note:@"日常显示全部；编程、专注、演示只保留重要与待处理消息；安静模式全部静默只进历史。"];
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

        [self section:@"预览" page:2];
        [self row:@"预览样例" controls:@[ [self previewSamplePopup] ]];
        [self previewRow:_layoutPreview
                  height:210
                keywords:@"预览 横幅 布局 位置 宽度 边距 正文行数"];
        [self section:@"位置与尺寸" page:2];
        [self row:@"横幅位置"
            controls:@[ self.position =
                            [self popup:@[ @"右上", @"顶部居中", @"左上", @"右下", @"底部居中", @"左下" ]] ]
                note:@"只影响横幅；灵动岛固定在屏幕顶部中央。"];
        [self row:@"展开宽度（pt）" controls:@[ self.width = [self field:@"宽度"] ]
                note:@"横幅与灵动岛共用；灵动岛默认展开宽度为 540 pt。"];
        [self row:@"屏幕边距（pt）" controls:@[ self.margin = [self field:@"边距"] ]
                note:@"横幅距屏幕边缘的留白。"];
        [self row:@"正文行数" controls:@[ self.lines = [self field:@"正文行数"] ]
                note:@"横幅与灵动岛共用。"];
        [self section:@"预览" page:3];
        [self row:@"预览样例" controls:@[ [self previewSamplePopup] ]];
        [self previewRow:_islandPreview
                  height:206
                keywords:@"预览 灵动岛 圆角 悬停"];
        [self section:@"显示方式" page:3];
        [self row:@"显示方式"
            controls:@[ self.displayMode = [self popup:@[ @"横幅", @"灵动岛", @"托盘窗口" ]] ]
                note:@"横幅出现在所选位置；灵动岛固定在屏幕顶部中央；托盘窗口以气泡从菜单栏图标下方弹出。"];
        self.islandRadius = [NSSlider sliderWithValue:32 minValue:0 maxValue:48 target:self
                                               action:@selector(changeIslandRadius)];
        _islandRadius.continuous = YES;
        self.radiusValue = [NSTextField labelWithString:@"32 pt"];
        [self row:@"灵动岛圆角"
            controls:@[ _islandRadius, _radiusValue,
                        [self button:@"默认" action:@selector(resetIslandRadius)] ]
                note:@"0–48 pt，默认 32 pt；拖动可立即预览。"];
        [self section:@"顶部悬停" page:3];
        [self row:@"顶部悬停区域宽度（pt）" controls:@[ self.triggerWidth = [self field:@"悬停区域宽度"] ]
                note:@"鼠标移到屏幕顶部中央这块区域会展开最近通知。"];
        [self row:@"顶部悬停区域高度（pt）" controls:@[ self.triggerHeight = [self field:@"悬停区域高度"] ]];
        [self row:@"展开等待时间（秒）" controls:@[ self.delay = [self field:@"展开等待时间"] ]
                note:@"默认 0.25 秒；0 表示立即展开。"];

        [self section:@"预览" page:4];
        [self row:@"预览样例" controls:@[ [self previewSamplePopup] ]];
        [self previewRow:_bannerPreview
                  height:236
                keywords:@"预览 横幅 外观 颜色 字号 圆角 内边距 不透明度"];
        [self section:@"横幅主题（仅横幅）" page:4];
        self.theme = [NSSegmentedControl segmentedControlWithLabels:@[ @"跟随系统", @"浅色", @"深色" ]
                                                       trackingMode:NSSegmentSwitchTrackingSelectOne
                                                             target:nil
                                                             action:nil];
        [_theme setAccessibilityLabel:@"应用外观"];
        [self row:@"应用外观" controls:@[ _theme ]
                note:@"这里的外观与配色只影响横幅，灵动岛使用独立样式。"];
        self.metrics = @[
            [self field:@"字号"], [self field:@"圆角"], [self field:@"左右内边距"], [self field:@"不透明度"]
        ];
        for (NSTextField *field in _metrics)
            field.placeholderString = @"默认";
        [self row:@"字号（pt）" controls:@[ _metrics[0] ]];
        [self row:@"横幅圆角（pt）" controls:@[ _metrics[1] ]];
        [self row:@"左右内边距（pt）" controls:@[ _metrics[2] ]];
        [self row:@"不透明度（%）" controls:@[ _metrics[3] ]];
        [self section:@"横幅配色（仅横幅）" page:4];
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
        self.undoButton = [self button:@"撤销修改" action:@selector(loadSettings)];
        [self place:_undoButton in:w frame:NSMakeRect(225, 14, 110, 32) mask:NSViewNotSizable];
        self.statusLabel = [NSTextField labelWithString:@""];
        _statusLabel.font = [NSFont systemFontOfSize:12];
        _statusLabel.textColor = NSColor.secondaryLabelColor;
        _statusLabel.lineBreakMode = NSLineBreakByTruncatingTail;
        [self place:_statusLabel in:w frame:NSMakeRect(345, 20, 310, 18) mask:NSViewWidthSizable];
        self.saveButton = [self button:@"保存" action:@selector(save)];
        _saveButton.keyEquivalent = @"\r";
        [self place:_saveButton in:w frame:NSMakeRect(672, 14, 98, 32) mask:NSViewMinXMargin];
    }
    if (!self.window.visible) {
        _settingsSearch.stringValue = @"";
        [self filterSettings];
        [self loadSettings];
    }
    [self show:self.window];
}
- (BOOL)windowShouldClose:(id)sender {
    if (!_dirty || _allowClose) {
        _allowClose = NO;
        return YES;
    }
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"关闭设置？";
    alert.informativeText = @"未保存的修改会丢失。";
    [alert addButtonWithTitle:@"取消"];
    [alert addButtonWithTitle:@"关闭"];
    __weak MDNSettingsWindow *weak = self;
    [alert beginSheetModalForWindow:self.window
                  completionHandler:^(NSModalResponse response) {
                      if (response == NSAlertSecondButtonReturn) {
                          weak.allowClose = YES;
                          [weak.window close];
                      }
                  }];
    return NO;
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
    [self edited];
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
    [self edited];
}
- (BOOL)invalid:(NSTextField *)field hint:(NSString *)hint {
    NSString *query =
        [_settingsSearch.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
    if (!query.length) {
        for (MDNSettingsGroup *box in _sections)
            if ([field isDescendantOf:box])
                _page = box.page;
        if (_sidebar.selectedRow != _page)
            [_sidebar selectRowIndexes:[NSIndexSet indexSetWithIndex:_page] byExtendingSelection:NO];
        [self filterSettings];
    }
    [field scrollRectToVisible:field.bounds];
    [self.window makeFirstResponder:field];
    _errorShown = YES;
    [self showStatus:[NSString stringWithFormat:@"请检查%@：%@", field.accessibilityLabel, hint]
               color:NSColor.systemRedColor];
    return NO;
}
- (BOOL)validateSettings {
    NSArray<NSTextField *> *fields = @[ _dwell, _width, _margin, _lines, _triggerWidth, _triggerHeight, _delay ];
    NSArray<NSNumber *> *min = @[ @0.1, @160, @0, @1, @40, @4, @0, @10, @0, @6, @60 ];
    NSArray<NSNumber *> *max = @[ @60, @1200, @80, @20, @600, @80, @1.5, @32, @48, @32, @100 ];
    NSArray<NSNumber *> *integers = @[ @NO, @NO, @NO, @YES, @YES, @YES, @NO, @NO, @NO, @NO, @NO ];
    NSUInteger i = 0;
    for (NSTextField *field in [fields arrayByAddingObjectsFromArray:_metrics]) {
        NSString *key = i < fields.count ? nil : self.metricKeys[i - fields.count];
        if (key && !field.stringValue.length) {
            [_draft removeObjectForKey:key];
            i++;
            continue;
        }
        double n = field.doubleValue;
        BOOL integer = integers[i].boolValue;
        if (![field.stringValue rangeOfString:@"^[0-9]+([.][0-9]+)?$" options:NSRegularExpressionSearch]
                 .length ||
            !isfinite(n) || n < min[i].doubleValue || n > max[i].doubleValue || (integer && n != floor(n)))
            return [self invalid:field
                            hint:[NSString stringWithFormat:@"请输入 %@ 到 %@ 之间的%@。", min[i], max[i],
                                                            integer ? @"整数" : @"数值"]];
        if (key)
            _draft[key] = @(n);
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
    NSInteger stored = [(self.host.settings[@"toast"][@"islandRadius"] ?: @32) integerValue];
    [self applyIslandRadius:stored ?: 32];
}
- (void)changeIslandRadius {
    [self applyIslandRadius:lround(_islandRadius.doubleValue)];
    [self edited];
}
- (void)resetIslandRadius {
    [self applyIslandRadius:32];
    [self edited];
}
- (void)loadSettings {
    if (!self.window)
        return;
    BOOL wasSaving = _saving;
    _saving = NO;
    [self restoreIslandRadius];
    NSDictionary *settings = self.host.settings;
    if (!settings)
        return;
    [self loadProfile:self.host.profile];
    NSDictionary *quiet = settings[@"quiet"], *toast = settings[@"toast"];
    NSString *backend = toast[@"backend"];
    [_displayMode selectItemAtIndex:[backend isEqual:@"island"] ? 1 : [backend isEqual:@"window"] ? 2 : 0];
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
    _delay.doubleValue = [toast[@"islandTriggerDelayMs"] doubleValue] / 1000.0;
    [_focus selectItemAtIndex:MAX(0, (NSInteger)[self.modes indexOfObject:settings[@"focus"]])];
    NSInteger themeIndex = [self.themes indexOfObject:settings[@"theme"]];
    _theme.selectedSegment = themeIndex == NSNotFound ? 0 : themeIndex;
    [_position selectItemAtIndex:MAX(0, (NSInteger)[self.positions
                                                    indexOfObject:settings[@"position"] ?: @"topRight"])];
    [_mirror selectItemAtIndex:MAX(0, (NSInteger)[self.mirrors
                                                    indexOfObject:settings[@"mirror"] ?: @"off"])];
    self.baseline = [self snapshot];
    _errorShown = NO;
    _savedFlash = wasSaving;
    _dirty = NO;
    [self refreshPreview];
    [self updateDirty];
}
- (void)saveFailed {
    _saving = NO;
    _savedFlash = NO;
    _errorShown = YES;
    [self updateDirty];
    [self showStatus:@"保存失败 · 请重试" color:NSColor.systemRedColor];
}
- (void)retrySaveStarted {
    _saving = YES;
    _errorShown = NO;
    _savedFlash = NO;
    _saveButton.enabled = NO;
    _undoButton.enabled = NO;
    [self showStatus:@"保存中…" color:NSColor.secondaryLabelColor];
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(saveTimeout) object:nil];
    [self performSelector:@selector(saveTimeout) withObject:nil afterDelay:1.5];
}
- (void)saveTimeout {
    if (!_saving)
        return;
    _saving = NO;
    _savedFlash = YES;
    self.baseline = [self snapshot];
    [self updateDirty];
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
    _errorShown = NO;
    _saving = YES;
    _savedFlash = NO;
    _saveButton.enabled = NO;
    _undoButton.enabled = NO;
    [self showStatus:@"保存中…" color:NSColor.secondaryLabelColor];
    [self.host send:@{
        @"type" : @"configure",
        @"profile" : _draft,
        @"focus" : self.modes[_focus.indexOfSelectedItem],
        @"dwell" : @(_dwell.doubleValue),
        @"island" : jsonBool(_displayMode.indexOfSelectedItem == 1),
        @"window" : jsonBool(_displayMode.indexOfSelectedItem == 2),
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
            @(MAX(0, lround(_delay.doubleValue * 1000)))
        ]
    }];
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(saveTimeout) object:nil];
    [self performSelector:@selector(saveTimeout) withObject:nil afterDelay:1.5];
}
@end
