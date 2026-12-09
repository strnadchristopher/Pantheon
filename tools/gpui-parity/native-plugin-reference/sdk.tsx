import { atom } from 'nanostores'
export { StatusDot } from '@/components/status-dot'
export { Badge } from '@/components/ui/badge'
export { Button } from '@/components/ui/button'
export { ColorSwatches } from '@/components/ui/color-swatches'
export { EmptyState } from '@/components/ui/empty-state'
export { ErrorState } from '@/components/ui/error-state'
export { GlyphSpinner } from '@/components/ui/glyph-spinner'
export { Input } from '@/components/ui/input'
export { SegmentedControl } from '@/components/ui/segmented-control'
export { Select,SelectContent,SelectItem,SelectTrigger,SelectValue } from '@/components/ui/select'
export { Separator } from '@/components/ui/separator'
export { Skeleton } from '@/components/ui/skeleton'
export { Switch } from '@/components/ui/switch'
export { Textarea } from '@/components/ui/textarea'
export { Tip,TooltipProvider } from '@/components/ui/tooltip'
export * as icons from '@/lib/icons'
export { PROFILE_SWATCHES } from '@/lib/profile-color'
export { fmtDayTime } from '@/lib/time'
export { cn } from '@/lib/utils'
export { useStore as useValue } from '@nanostores/react'
export { useMutation,useQuery,useQueryClient } from '@tanstack/react-query'
export { atom } from 'nanostores'
export const PANES_AREA='panes',ROUTES_AREA='routes',SIDEBAR_NAV_AREA='nav',PALETTE_AREA='palette',TRANSCRIPT_DIRECTIVE_AREA='directive'
export const STATUSBAR_AREAS={right:'status-right'}, SESSION_ROW_AREAS={leading:'leading',trailing:'trailing'}
export const bundles={};

export function usePluginI18n(id){return (key,...args)=>{const text=bundles[id]?.[key]??key;

return typeof text==='function'?text(...args):text}}

const owner=atom({connectionId:'fixture',profile:'default'})
export const host={
 state:{focusedSessionOwner:owner,profile:atom('default'),connection:atom('fixture')},
 profileRoutes:async()=>[{connectionId:'fixture',profile:'default',targetProfile:'default'}],
 requestProfile:async()=>({code:0,output:JSON.stringify(window.fixtures.quota)}),
 composer:{submit:(_,text)=>{window.sent.push(text);

return true},insertText:async(_,text)=>{window.sent.push(text);

return true},focus:()=>{}},
 sessions:{setColor:()=>{}},onEvent:()=>()=>{},navigate:()=>{},notify:()=>{},
};
