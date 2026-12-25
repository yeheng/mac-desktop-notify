#import "Windows.h"
#import "HistoryCell.h"

@interface MDNHistoryWindow ()
@property(strong) NSArray *history, *rows;
@property BOOL undo, stackOnly;
@property(strong) NSTableView *table;
@property(strong) NSSearchField *search;
@property(strong) NSPopUpButton *filter, *groups;
@property(strong) NSTextView *detail;
@property(strong) NSSegmentedControl *scope;
@property(strong) NSButton *readButton, *pinButton, *removeButton, *undoButton, *resetButton;
@property(strong) NSStackView *tools;
@property(strong) NSTextField *placeholder;
@property(strong) NSProgressIndicator *taskProgress;
@property(strong) NSView *actions;
@property(strong) NSDictionary *detailItem;
@property(strong) NSButton *helpButton;
@property BOOL globalSearch;
@property NSInteger savedSegment, savedFilterTag, savedGroupIndex;
@property(copy) NSString *savedSearch;
@end

@implementation MDNHistoryWindow
- (NSEvent *)handleKey:(NSEvent *)event {
    NSString *key = event.charactersIgnoringModifiers.lowercaseString;
    BOOL cmd = (event.modifierFlags & NSEventModifierFlagCommand) != 0;
    if (cmd && ([key isEqual:@"f"] || [key isEqual:@"j"])) {
        if ([key isEqual:@"j"])
            [self beginGlobalSearch];
        [self.window makeFirstResponder:self.search];
        return nil;
    }
    if (event.keyCode == 53) {
        if (_globalSearch) {
            [self endGlobalSearch];
        } else if (self.stackOnly) {
            [self.window close];
        } else if (self.window.firstResponder == self.search) {
            if (self.search.stringValue.length) {
                self.search.stringValue = @"";
                [self reload];
            } else {
                [self.window makeFirstResponder:self.table];
            }
        } else if (_scope.selectedSegment != 0 || self.historyFilter > 2 ||
                   _groups.indexOfSelectedItem > 0) {
            [self resetHistory];
        } else {
            [self.window makeFirstResponder:self.table];
        }
        return nil;
    }
    if (self.window.firstResponder == self.table) {
        if (event.keyCode == 36) {
            [self openSelected];
            return nil;
        }
        if (cmd && [key isEqual:@"z"]) {
            [self.host send:@{@"type" : @"undo"}];
            return nil;
        }
        if (event.keyCode == 51) {
            [self deleteSelection];
            return nil;
        }
    }
    return event;
}
- (void)beginGlobalSearch {
    if (!_globalSearch) {
        _savedSegment = _scope.selectedSegment;
        _savedFilterTag = _filter.selectedItem.tag;
        _savedGroupIndex = _groups.indexOfSelectedItem;
        _savedSearch = self.search.stringValue ?: @"";
        _globalSearch = YES;
    }
    [self selectFilterTag:0];
    _scope.selectedSegment = 0;
    if (_groups.numberOfItems)
        [_groups selectItemAtIndex:0];
    self.search.stringValue = @"";
    [self filterChanged:_scope];
}
- (void)endGlobalSearch {
    _globalSearch = NO;
    _scope.selectedSegment = _savedSegment;
    [self selectFilterTag:_savedFilterTag];
    if (_savedGroupIndex >= 0 && _savedGroupIndex < (NSInteger)_groups.numberOfItems)
        [_groups selectItemAtIndex:_savedGroupIndex];
    self.search.stringValue = _savedSearch ?: @"";
    _stackOnly = self.historyFilter == 8;
    [self.host send:@{@"type" : @"history", @"visible" : @YES, @"stack" : jsonBool(_stackOnly)}];
    [self.host pause];
    [self reload];
    [self.window makeFirstResponder:self.table];
}
- (void)selectFilterTag:(NSInteger)tag {
    for (NSMenuItem *item in _filter.menu.itemArray)
        if (item.tag == tag) {
            [_filter selectItem:item];
            return;
        }
    [_filter selectItemAtIndex:0];
}
- (void)addHeader:(NSString *)title toMenu:(NSMenu *)menu {
    NSMenuItem *item = [NSMenuItem new];
    item.title = title;
    item.enabled = NO;
    [menu addItem:item];
}
- (void)addStateItem:(NSString *)title tag:(NSInteger)tag toMenu:(NSMenu *)menu {
    NSMenuItem *item = [menu addItemWithTitle:title action:@selector(stateItemSelected:) keyEquivalent:@""];
    item.target = self;
    item.tag = tag;
}
- (void)stateItemSelected:(NSMenuItem *)item {
    [_filter selectItem:item];
    [self filterChanged:_filter];
}
- (void)showShortcuts {
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"通知中心快捷键";
    alert.informativeText =
        @"⌘F  搜索当前范围\n⌘J  跨全部搜索（Esc 恢复之前的筛选）\n↑ ↓  移动选择\n回车 / 双击  打开所选通知的链接\nDelete  删除所选通知\n⌘Z  撤销最近一次删除\nEsc  取消搜索 / 退出筛选 / 关闭在屏列表";
    [alert addButtonWithTitle:@"好"];
    [alert beginSheetModalForWindow:self.window completionHandler:nil];
}
- (void)windowWillClose:(NSNotification *)n {
    _stackOnly = NO;
    _globalSearch = NO;
    [self.host pause];
    [self.host send:@{@"type" : @"history", @"visible" : @NO}];
    self.history = nil;
    self.rows = nil;
    [_table reloadData];
    [self updateDetail];
}
- (void)updateHistory:(NSArray *)items undo:(BOOL)undo {
    if (!self.window.visible)
        return;
    self.history = items;
    _undo = undo;
    if (!_stackOnly)
        [self reload];
}
- (void)showSettings {
    [self.host showSettings];
}
- (NSTextView *)textIn:(NSWindow *)w frame:(NSRect)r {
    NSScrollView *sc = [NSTextView scrollableTextView];
    NSTextView *view = sc.documentView;
    view.editable = NO;
    view.richText = NO;
    view.linkTextAttributes = @{
        NSForegroundColorAttributeName : NSColor.linkColor,
        NSUnderlineStyleAttributeName : @(NSUnderlineStyleSingle)
    };
    view.textContainerInset = NSMakeSize(14, 16);
    view.font = [NSFont systemFontOfSize:14];
    [self place:sc in:w frame:r mask:NSViewWidthSizable | NSViewHeightSizable];
    return view;
}
- (void)showHistory:(NSInteger)filter {
    if (!self.window) {
        NSDictionary *size = self.host.settings[@"history"];
        CGFloat w = MAX(780, [size[@"width"] doubleValue]), h = MAX(460, [size[@"height"] doubleValue]);
        NSWindow *window = self.window = [self window:@"通知中心" width:w height:h];
        self.scope = [NSSegmentedControl segmentedControlWithLabels:@[ @"全部", @"待处理", @"进行中" ]
                                                      trackingMode:NSSegmentSwitchTrackingSelectOne
                                                            target:self action:@selector(filterChanged:)];
        _scope.segmentDistribution = NSSegmentDistributionFillEqually;
        [self place:_scope in:window frame:NSMakeRect(14, h - 43, 204, 28) mask:NSViewMinYMargin];
        self.filter = [[NSPopUpButton alloc] initWithFrame:NSZeroRect pullsDown:NO];
        NSMenu *stateMenu = [NSMenu new];
        NSMenuItem *none = [stateMenu addItemWithTitle:@"状态筛选"
                                               action:@selector(stateItemSelected:)
                                        keyEquivalent:@""];
        none.target = self;
        none.tag = 0;
        [stateMenu addItem:NSMenuItem.separatorItem];
        [self addHeader:@"阅读状态" toMenu:stateMenu];
        [self addStateItem:@"未读" tag:3 toMenu:stateMenu];
        [stateMenu addItem:NSMenuItem.separatorItem];
        [self addHeader:@"任务结果" toMenu:stateMenu];
        [self addStateItem:@"失败或中断" tag:4 toMenu:stateMenu];
        [self addStateItem:@"已完成或取消" tag:5 toMenu:stateMenu];
        [self addStateItem:@"未送达" tag:6 toMenu:stateMenu];
        [stateMenu addItem:NSMenuItem.separatorItem];
        [self addHeader:@"展示状态" toMenu:stateMenu];
        [self addStateItem:@"未展示" tag:7 toMenu:stateMenu];
        [self addStateItem:@"正在显示" tag:8 toMenu:stateMenu];
        _filter.menu = stateMenu;
        [_filter selectItemAtIndex:0];
        [_filter setAccessibilityLabel:@"状态筛选"];
        _filter.toolTip = @"按阅读、任务结果或展示状态筛选";
        [self place:_filter in:window frame:NSMakeRect(226, h - 44, 112, 30) mask:NSViewMinYMargin];
        self.groups = [NSPopUpButton new];
        _groups.target = self;
        _groups.action = @selector(filterChanged:);
        [_groups setAccessibilityLabel:@"分组"];
        [self place:_groups in:window frame:NSMakeRect(346, h - 44, 118, 30) mask:NSViewMinYMargin];
        self.search = [NSSearchField new];
        _search.placeholderString = @"搜索标题、正文、来源与分组";
        _search.delegate = self;
        _search.toolTip = @"⌘F 搜索当前范围；⌘J 搜索全部";
        [self place:_search in:window frame:NSMakeRect(472, h - 42, w - 558, 27)
               mask:NSViewWidthSizable | NSViewMinYMargin];
        NSButton *gear = [NSButton buttonWithTitle:@"" target:self action:@selector(showSettings)];
        gear.image = [NSImage imageWithSystemSymbolName:@"gearshape" accessibilityDescription:nil];
        gear.bordered = NO;
        gear.toolTip = @"通知设置";
        [gear setAccessibilityLabel:@"设置"];
        [self place:gear in:window frame:NSMakeRect(w - 40, h - 44, 28, 30)
               mask:NSViewMinXMargin | NSViewMinYMargin];
        self.helpButton = [NSButton buttonWithTitle:@"" target:self action:@selector(showShortcuts)];
        _helpButton.image =
            [NSImage imageWithSystemSymbolName:@"questionmark.circle" accessibilityDescription:nil];
        _helpButton.bordered = NO;
        _helpButton.toolTip = @"快捷键与操作提示";
        [_helpButton setAccessibilityLabel:@"快捷键帮助"];
        [self place:_helpButton in:window frame:NSMakeRect(w - 72, h - 44, 28, 30)
               mask:NSViewMinXMargin | NSViewMinYMargin];
        self.table = [NSTableView new];
        _table.headerView = nil;
        _table.rowHeight = 62;
        _table.style = NSTableViewStylePlain;
        [_table setAccessibilityLabel:@"通知列表"];
        _table.allowsMultipleSelection = YES;
        _table.dataSource = self;
        _table.delegate = self;
        _table.target = self;
        _table.doubleAction = @selector(openSelected);
        NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:@"message"];
        column.width = 310;
        [_table addTableColumn:column];
        NSScrollView *sc = [NSScrollView new];
        sc.documentView = _table;
        sc.hasVerticalScroller = YES;
        sc.autohidesScrollers = YES;
        [self place:sc in:window frame:NSMakeRect(14, 56, 314, h - 112) mask:NSViewHeightSizable];
        _table.columnAutoresizingStyle = NSTableViewLastColumnOnlyAutoresizingStyle;
        [_table sizeLastColumnToFit];
        self.detail = [self textIn:window frame:NSMakeRect(340, 106, w - 354, h - 162)];
        self.taskProgress = [NSProgressIndicator new];
        _taskProgress.indeterminate = NO;
        _taskProgress.maxValue = 1;
        [_taskProgress setAccessibilityLabel:@"任务进度"];
        [self place:_taskProgress in:window frame:NSMakeRect(356, 94, w - 386, 8) mask:NSViewWidthSizable];
        self.actions = [NSView new];
        [self place:_actions in:window frame:NSMakeRect(340, 54, w - 354, 34) mask:NSViewWidthSizable];
        self.placeholder = [NSTextField labelWithString:@""];
        _placeholder.alignment = NSTextAlignmentCenter;
        _placeholder.font = [NSFont systemFontOfSize:16 weight:NSFontWeightMedium];
        _placeholder.textColor = NSColor.secondaryLabelColor;
        self.resetButton = [self button:@"查看全部" action:@selector(emptyAction)];
        NSAutoresizingMaskOptions center = NSViewMinXMargin | NSViewMaxXMargin | NSViewMinYMargin | NSViewMaxYMargin;
        [self place:_placeholder in:window frame:NSMakeRect(w/2-166, h/2+6, 332, 26) mask:center];
        [self place:_resetButton in:window frame:NSMakeRect(w/2-68, h/2-36, 136, 30) mask:center];
        self.readButton = [self button:@"标为已读" action:@selector(operation:)];
        self.pinButton = [self button:@"置顶" action:@selector(operation:)];
        self.removeButton = [self button:@"删除" action:@selector(operation:)];
        _removeButton.tag = 4;
        self.undoButton = [self button:@"撤销删除" action:@selector(operation:)];
        _undoButton.tag = 5;
        _readButton.toolTip = @"切换所选通知的已读状态";
        _pinButton.toolTip = @"置顶或取消置顶所选通知";
        _removeButton.toolTip = @"删除所选通知（Delete）";
        _undoButton.toolTip = @"撤销最近一次删除（⌘Z）";
        NSStackView *batch = [NSStackView stackViewWithViews:@[ _readButton, _pinButton, _removeButton, _undoButton ]];
        batch.spacing = 2;
        [self place:batch in:window frame:NSMakeRect(12, 12, 318, 32) mask:0];
        self.tools = [NSStackView new];
        NSArray<NSString *> *toolNames = @[ @"复制原文", @"打开原文", @"5 分钟后提醒", @"静音此组" ];
        NSArray<NSString *> *toolTips = @[
            @"复制 Markdown 原文", @"在浏览器打开原文（回车）", @"5 分钟后再次提醒",
            @"仅静音之后到达的这一组通知"
        ];
        for (NSUInteger i = 0; i < toolNames.count; i++) {
            NSButton *b = [self button:toolNames[i] action:@selector(operation:)];
            b.tag = 6 + i;
            b.toolTip = toolTips[i];
            [_tools addArrangedSubview:b];
        }
        [self place:_tools in:window frame:NSMakeRect(340, 12, w - 354, 32) mask:NSViewWidthSizable];
    }
    [self selectFilterTag:filter > 2 ? filter : 0];
    _scope.selectedSegment = filter > 2 ? -1 : filter;
    _search.stringValue = @"";
    [_groups selectItemAtIndex:0];
    [self filterChanged:nil];
    [self show:self.window];
}
- (NSInteger)historyFilter {
    NSInteger tag = _filter.selectedItem.tag;
    return tag > 0 ? tag : MAX(0, _scope.selectedSegment);
}
- (void)resetHistory {
    _scope.selectedSegment = 0;
    [self selectFilterTag:0];
    [_groups selectItemAtIndex:0];
    _search.stringValue = @"";
    [self filterChanged:_scope];
}
- (void)emptyAction {
    if (!_history.count && !self.historyFilter && !_search.stringValue.length)
        [self.host send:@{@"type" : @"test"}];
    else
        [self resetHistory];
}
- (void)filterChanged:(id)sender {
    if (sender == _groups) {
        [self reload];
        return;
    }
    if (sender == _scope)
        [self selectFilterTag:0];
    if (sender == _filter)
        _scope.selectedSegment = _filter.selectedItem.tag > 0 ? -1 : 0;
    _stackOnly = self.historyFilter == 8;
    [self.host send:@{@"type" : @"history", @"visible" : @YES, @"stack" : jsonBool(_stackOnly)}];
    [self.host pause];
    [self reload];
}
- (void)controlTextDidChange:(NSNotification *)n {
    [self reload];
}
- (void)reload {
    if (!_table)
        return;
    NSArray *all = _stackOnly ? self.host.live : _history;
    NSString *group = _groups.indexOfSelectedItem > 0 ? _groups.titleOfSelectedItem : nil;
    NSMutableOrderedSet *names = [NSMutableOrderedSet orderedSetWithObject:@"全部分组"];
    NSMutableArray *rows = [NSMutableArray array];
    for (NSDictionary *i in all)
        if ([i[@"group"] length])
            [names addObject:i[@"group"]];
    if (![_groups.itemTitles isEqual:names.array]) {
        [_groups removeAllItems];
        [_groups addItemsWithTitles:names.array];
    }
    if (group && [names containsObject:group])
        [_groups selectItemWithTitle:group];
    else
        group = nil;
    for (NSDictionary *i in all) {
        if (group && ![group isEqual:i[@"group"]])
            continue;
        if (_search.stringValue.length &&
            ![[NSString stringWithFormat:@"%@ %@ %@ %@ %@", i[@"title"], i[@"markdown"], i[@"source"],
                                                   i[@"group"],
                                                   [i[@"tags"] isKindOfClass:NSArray.class]
                                                       ? [i[@"tags"] componentsJoinedByString:@" "]
                                                       : @""]
                localizedCaseInsensitiveContainsString:_search.stringValue])
            continue;
        NSString *state = value(i[@"state"]);
        switch (self.historyFilter) {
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
            if (![state isEqual:@"succeeded"] && ![state isEqual:@"cancelled"])
                continue;
            break;
        case 6:
            if (![i[@"undelivered"] boolValue] && ![i[@"retry"] boolValue])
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
    BOOL reveal = !selected.count;
    if (_selection && [[rows valueForKey:@"id"] containsObject:_selection]) {
        reveal = YES;
        [selected removeAllObjects];
        [selected addObject:_selection];
        self.selection = nil;
    }
    self.rows = rows;
    NSUInteger unread = 0;
    for (NSDictionary *item in rows)
        if (![item[@"read"] boolValue])
            unread++;
    NSString *active = _filter.selectedItem.tag > 0 ? _filter.titleOfSelectedItem : nil;
    self.window.subtitle = [NSString stringWithFormat:@"%@%lu 条通知 · %lu 条未读",
                               active.length ? [active stringByAppendingString:@" · "] : @"",
                               (unsigned long)rows.count, (unsigned long)unread];
    [_table reloadData];
    NSIndexSet *indices = [rows
        indexesOfObjectsPassingTest:^BOOL(NSDictionary *item, __unused NSUInteger idx, __unused BOOL *stop) {
            return [selected containsObject:item[@"id"]];
        }];
    if (!indices.count && rows.count) {
        indices = [NSIndexSet indexSetWithIndex:0];
        reveal = YES;
    }
    [_table selectRowIndexes:indices byExtendingSelection:NO];
    if (indices.count && reveal)
        [_table scrollRowToVisible:indices.firstIndex];
    [self updateDetail];
}
- (NSInteger)numberOfRowsInTableView:(NSTableView *)v {
    return _rows.count;
}
- (NSView *)tableView:(NSTableView *)v viewForTableColumn:(NSTableColumn *)col row:(NSInteger)row {
    NSDictionary *i = _rows[row];
    MDNHistoryCell *cell = [v makeViewWithIdentifier:@"row" owner:self];
    if (!cell)
        cell = [[MDNHistoryCell alloc] initWithFrame:NSMakeRect(0, 0, 310, 62)];
    [cell displayItem:i];
    return cell;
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
    NSArray *selected = self.selected;
    NSDictionary *i = selected.count == 1 ? selected.firstObject : nil;
    BOOL hasUnread = NO, unpinned = NO;
    for (NSDictionary *row in selected) {
        hasUnread |= ![row[@"read"] boolValue];
        unpinned |= ![row[@"pinned"] boolValue];
    }
    _readButton.title = hasUnread ? @"标为已读" : @"标为未读";
    _readButton.tag = hasUnread ? 0 : 1;
    _pinButton.title = unpinned ? @"置顶" : @"取消置顶";
    _pinButton.tag = unpinned ? 2 : 3;
    _readButton.enabled = _pinButton.enabled = _removeButton.enabled = selected.count > 0;
    _undoButton.enabled = _undo;
    _tools.hidden = !i;
    _detail.enclosingScrollView.hidden = !i;
    _table.enclosingScrollView.hidden = !_rows.count;
    _placeholder.hidden = i != nil;
    _resetButton.hidden = _rows.count > 0;
    if (!_rows.count) {
        BOOL query = _search.stringValue.length || _groups.indexOfSelectedItem > 0;
        NSArray *messages = @[ @"暂无通知", @"暂无待处理请求", @"当前没有进行中的任务", @"已全部阅读",
                               @"没有失败或中断的任务", @"没有已完成或取消的任务", @"没有未送达的决定",
                               @"没有未展示的通知", @"当前没有正在显示的通知" ];
        _placeholder.stringValue = query ? @"没有找到匹配的通知" : messages[self.historyFilter];
        _resetButton.title = query ? @"清除筛选" : self.historyFilter ? @"查看全部" : @"发送测试通知";
    } else if (!i) {
        _placeholder.stringValue = selected.count ? [NSString stringWithFormat:@"已选择 %lu 条通知", (unsigned long)selected.count]
                                                  : @"选择一条通知查看详情";
    }
    NSRect frame = _placeholder.frame;
    frame.origin.x = (self.window.contentView.bounds.size.width - frame.size.width + (_rows.count ? 326 : 0)) / 2;
    _placeholder.frame = frame;
    NSArray *buttons = i[@"actions"] ?: @[];
    BOOL rebuild = ![_detailItem[@"id"] isEqual:i[@"id"]] ||
                   ![_detailItem[@"revision"] isEqual:i[@"revision"]] ||
                   ![_detailItem[@"actions"] isEqual:buttons] ||
                   [_detailItem[@"retry"] boolValue] != [i[@"retry"] boolValue];
    self.detailItem = i;
    if (rebuild) {
        for (NSView *v in _actions.subviews)
            [v removeFromSuperview];
    }
    _taskProgress.hidden = !value(i[@"progress"]);
    _taskProgress.doubleValue = [value(i[@"progress"]) doubleValue];
    if (!i) {
        _detail.string = @"";
        return;
    }
    for (NSButton *b in _tools.arrangedSubviews) {
        switch (b.tag) {
        case 6: b.enabled = [i[@"markdown"] length] > 0; break;
        case 7: b.enabled = [i[@"link"] boolValue]; break;
        case 8:
            b.title = [i[@"reminder"] boolValue] ? @"取消提醒" : @"5 分钟后提醒";
            b.enabled = [i[@"canRemind"] boolValue];
            break;
        case 9:
            b.title = [i[@"muted"] boolValue] ? @"解除静音" : @"静音此组";
            b.enabled = [i[@"group"] length] > 0;
            break;
        }
    }
    NSAttributedString *content = historyDetail(i);
    if (![_detail.textStorage isEqualToAttributedString:content]) {
        [_detail.textStorage setAttributedString:content];
        [_detail scrollRangeToVisible:NSMakeRange(0, 0)];
    }
    if (!rebuild)
        return;
    for (NSDictionary *a in buttons) {
        NSString *title = actionTitle(a);
        NSButton *b = [self button:title action:@selector(historyAction:)];
        b.tag = [i[@"actions"] indexOfObjectIdenticalTo:a];
        b.toolTip = title;
        b.cell.lineBreakMode = NSLineBreakByTruncatingTail;
        if ([a[@"style"] isEqual:@"danger"])
            b.contentTintColor = NSColor.systemRedColor;
        else if ([a[@"style"] isEqual:@"primary"])
            b.bezelColor = NSColor.controlAccentColor;
        [_actions addSubview:b];
    }
    if ([i[@"retry"] boolValue])
        [_actions addSubview:[self button:@"重试原决定…" action:@selector(retrySelected:)]];
    [self layoutActionButtons];
}
- (void)layoutActionButtons {
    NSArray<NSButton *> *buttons = _actions.subviews;
    NSInteger count = buttons.count;
    if (!count)
        return;
    CGFloat available = MAX(160, NSWidth(_actions.bounds));
    CGFloat gap = 8;
    CGFloat widths[16];
    CGFloat total = 0;
    for (NSInteger i = 0; i < count && i < 16; i++) {
        NSButton *button = buttons[i];
        button.font = [NSFont systemFontOfSize:13];
        CGFloat width = MIN(MAX(76, ceil(button.intrinsicContentSize.width) + 14), 200);
        widths[i] = width;
        total += width;
    }
    CGFloat maxTotal = available - gap * (count - 1);
    CGFloat scale = total > maxTotal && total > 0 ? MAX(0.35, maxTotal / total) : 1;
    CGFloat x = 0;
    for (NSInteger i = 0; i < count && i < 16; i++) {
        NSButton *button = buttons[i];
        CGFloat width = MAX(56, floor(widths[i] * scale));
        if (x + width > available)
            width = MAX(0, available - x);
        button.frame = NSMakeRect(x, 2, width, 30);
        button.autoresizingMask = NSViewNotSizable;
        button.cell.lineBreakMode = NSLineBreakByTruncatingTail;
        x += width + gap;
    }
}
- (void)retrySelected:(NSButton *)sender {
    if ([_actions.subviews containsObject:sender] && [_detailItem[@"retry"] boolValue])
        [self.host retry:_detailItem];
}
- (void)historyAction:(NSButton *)sender {
    if ([_actions.subviews containsObject:sender] && (NSUInteger)sender.tag < [_detailItem[@"actions"] count])
        [self.host invoke:_detailItem action:_detailItem[@"actions"][sender.tag]];
}
- (void)openSelected {
    NSDictionary *i = self.selected.firstObject;
    if (self.selected.count == 1 && [i[@"link"] boolValue])
        [self.host send:@{@"type" : @"tap", @"id" : i[@"id"]}];
}
- (void)deleteSelection {
    NSArray *selected = [self selected];
    NSArray *ids = [selected valueForKey:@"id"];
    if (!ids.count)
        return;
    NSUInteger waiting = 0;
    for (NSDictionary *item in selected)
        if ([item[@"pending"] boolValue])
            waiting++;
    NSString *detail = waiting
        ? [NSString stringWithFormat:@"所选通知中有 %lu 条仍在等待答复，删除后这些请求会结束。可立即撤销删除。",
                                     (unsigned long)waiting]
        : @"删除后可在底部点「撤销删除」恢复（⌘Z）。";
    if (confirmSafe(@"删除选中的通知？", detail, @"删除", nil))
        [self.host send:@{@"type" : @"remove", @"ids" : ids}];
}
- (void)operation:(NSButton *)sender {
    NSArray *selected = self.selected;
    NSDictionary *i = selected.firstObject;
    NSArray *ids = [selected valueForKey:@"id"];
    if (sender.tag == 5) {
        if (_undo)
            [self.host send:@{@"type" : @"undo"}];
        return;
    }
    if (!i || (sender.tag >= 6 && selected.count != 1))
        return;
    switch (sender.tag) {
    case 0:
    case 1:
        [self.host send:@{@"type" : @"read", @"ids" : ids, @"read" : jsonBool(sender.tag == 0)}];
        break;
    case 2:
    case 3:
        [self.host send:@{@"type" : @"pin", @"ids" : ids, @"pinned" : jsonBool(sender.tag == 2)}];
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
            [self.host send:@{
                @"type" : @"remind",
                @"id" : i[@"id"],
                @"minutes" : [i[@"reminder"] boolValue] ? NSNull.null : @5
            }];
        break;
    case 9:
        if ([i[@"group"] length])
            [self.host mute:i];
        break;
    }
}
@end
