import { StyleSheet } from "react-native";

export const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
  scroll: {
    flex: 1,
  },
  scrollContent: {
    paddingBottom: 40,
  },
  footerStamp: {
    paddingTop: 32,
    paddingBottom: 24,
    paddingHorizontal: 20,
    alignItems: "center",
  },
  footerStampText: {
    fontSize: 12.5,
    lineHeight: 18,
    opacity: 0.65,
  },
  loadingWrap: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 20,
    paddingVertical: 18,
  },
  loadingText: {
    fontSize: 14.5,
  },
  emptyWrap: {
    paddingHorizontal: 20,
    paddingVertical: 16,
  },
  emptyText: {
    fontSize: 14.5,
    lineHeight: 21,
  },
  statusDot: {
    width: 9,
    height: 9,
    borderRadius: 999,
  },
  hairlineBlock: {
    height: StyleSheet.hairlineWidth,
    marginHorizontal: 20,
    marginVertical: 8,
  },
  skillsSectionHeader: {
    paddingHorizontal: 20,
    paddingBottom: 6,
  },
  skillsSectionHeaderCompact: {
    paddingTop: 12,
  },
  skillsSectionHeaderRegular: {
    paddingTop: 24,
  },
  skillsSectionHeaderText: {
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "600",
    letterSpacing: 0.1,
  },
  drawerActions: {
    gap: 10,
  },
  drawerMeta: {
    fontSize: 13,
    lineHeight: 19,
  },
  oauthCodeBox: {
    borderRadius: 14,
    paddingHorizontal: 16,
    paddingVertical: 14,
    alignItems: "center",
    gap: 4,
  },
  oauthCodeValue: {
    fontSize: 22,
    fontWeight: "700",
    letterSpacing: 2,
  },
  qrPad: {
    alignSelf: "center",
    backgroundColor: "#ffffff",
    padding: 14,
    borderRadius: 20,
  },
  qrCaption: {
    fontSize: 13,
    textAlign: "center",
  },
  approvalBlock: {
    marginHorizontal: 20,
    marginTop: 8,
    marginBottom: 8,
    borderRadius: 18,
    padding: 16,
    gap: 10,
  },
  approvalCode: {
    fontSize: 26,
    fontWeight: "700",
    letterSpacing: 3,
  },
  approvalRow: {
    flexDirection: "row",
    gap: 10,
    marginTop: 4,
  },
  // Wide / Unfolded Fold 2-column split (borderless tonal separation)
  wideRoot: {
    flex: 1,
    flexDirection: "row",
    minWidth: 0,
    minHeight: 0,
  },
  wideRail: {
    width: 268,
    flexShrink: 0,
    paddingTop: 6,
    borderRightWidth: StyleSheet.hairlineWidth,
  },
  wideDetailSkillsHost: {
    flex: 1,
    width: "100%",
    maxWidth: 676,
    alignSelf: "center",
    paddingHorizontal: 28,
  },
  wideDetailSkillsContent: {
    paddingTop: 22,
    paddingBottom: 48,
  },
  wideRailList: {
    paddingHorizontal: 10,
    paddingBottom: 24,
    gap: 2,
  },
  wideNavItem: {
    height: 46,
    borderRadius: 12,
    paddingHorizontal: 12,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  wideNavTitle: {
    flex: 1,
    fontSize: 15,
    fontWeight: "500",
  },
  wideNavValue: {
    maxWidth: 88,
    fontSize: 12.5,
  },
  wideDetailScroll: {
    flex: 1,
    minWidth: 0,
  },
  wideDetailContent: {
    paddingHorizontal: 28,
    paddingTop: 22,
    paddingBottom: 48,
    alignItems: "center",
  },
  wideDetailColumn: {
    width: "100%",
    maxWidth: 620,
  },
  wideDetailHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 20,
    paddingBottom: 14,
  },
  wideDetailHeading: {
    fontSize: 24,
    lineHeight: 30,
    fontWeight: "600",
    letterSpacing: -0.4,
  },
});
