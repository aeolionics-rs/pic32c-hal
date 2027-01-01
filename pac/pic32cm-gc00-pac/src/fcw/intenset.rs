#[doc = "Register `INTENSET` reader"]
pub type R = crate::R<IntensetSpec>;
#[doc = "Register `INTENSET` writer"]
pub type W = crate::W<IntensetSpec>;
#[doc = "NVM Operation Done Interrupt Set Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doneselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Doneselect> for bool {
    #[inline(always)]
    fn from(variant: Doneselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `DONE` reader - NVM Operation Done Interrupt Set Enable"]
pub type DoneR = crate::BitReader<Doneselect>;
impl DoneR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Doneselect {
        match self.bits {
            false => Doneselect::_0,
            true => Doneselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Doneselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Doneselect::_1
    }
}
#[doc = "Field `DONE` writer - NVM Operation Done Interrupt Set Enable"]
pub type DoneW<'a, REG> = crate::BitWriter<'a, REG, Doneselect>;
impl<'a, REG> DoneW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Doneselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Doneselect::_1)
    }
}
#[doc = "Key Error Interrupt Set Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyerrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Keyerrselect> for bool {
    #[inline(always)]
    fn from(variant: Keyerrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `KEYERR` reader - Key Error Interrupt Set Enable"]
pub type KeyerrR = crate::BitReader<Keyerrselect>;
impl KeyerrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Keyerrselect {
        match self.bits {
            false => Keyerrselect::_0,
            true => Keyerrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Keyerrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Keyerrselect::_1
    }
}
#[doc = "Field `KEYERR` writer - Key Error Interrupt Set Enable"]
pub type KeyerrW<'a, REG> = crate::BitWriter<'a, REG, Keyerrselect>;
impl<'a, REG> KeyerrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Keyerrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Keyerrselect::_1)
    }
}
#[doc = "Configuration Error Interrupt Set Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cfgerrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Cfgerrselect> for bool {
    #[inline(always)]
    fn from(variant: Cfgerrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `CFGERR` reader - Configuration Error Interrupt Set Enable"]
pub type CfgerrR = crate::BitReader<Cfgerrselect>;
impl CfgerrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Cfgerrselect {
        match self.bits {
            false => Cfgerrselect::_0,
            true => Cfgerrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Cfgerrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Cfgerrselect::_1
    }
}
#[doc = "Field `CFGERR` writer - Configuration Error Interrupt Set Enable"]
pub type CfgerrW<'a, REG> = crate::BitWriter<'a, REG, Cfgerrselect>;
impl<'a, REG> CfgerrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Cfgerrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Cfgerrselect::_1)
    }
}
#[doc = "FIFO Underrun during Row Write Interrupt Set Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fifoerrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Fifoerrselect> for bool {
    #[inline(always)]
    fn from(variant: Fifoerrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `FIFOERR` reader - FIFO Underrun during Row Write Interrupt Set Enable"]
pub type FifoerrR = crate::BitReader<Fifoerrselect>;
impl FifoerrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Fifoerrselect {
        match self.bits {
            false => Fifoerrselect::_0,
            true => Fifoerrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Fifoerrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Fifoerrselect::_1
    }
}
#[doc = "Field `FIFOERR` writer - FIFO Underrun during Row Write Interrupt Set Enable"]
pub type FifoerrW<'a, REG> = crate::BitWriter<'a, REG, Fifoerrselect>;
impl<'a, REG> FifoerrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Fifoerrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Fifoerrselect::_1)
    }
}
#[doc = "AHB Bus Error during Row Write Interrupt Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buserrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Buserrselect> for bool {
    #[inline(always)]
    fn from(variant: Buserrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `BUSERR` reader - AHB Bus Error during Row Write Interrupt Enable"]
pub type BuserrR = crate::BitReader<Buserrselect>;
impl BuserrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Buserrselect {
        match self.bits {
            false => Buserrselect::_0,
            true => Buserrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Buserrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Buserrselect::_1
    }
}
#[doc = "Field `BUSERR` writer - AHB Bus Error during Row Write Interrupt Enable"]
pub type BuserrW<'a, REG> = crate::BitWriter<'a, REG, Buserrselect>;
impl<'a, REG> BuserrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Buserrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Buserrselect::_1)
    }
}
#[doc = "Write Protection Error Interrupt Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wperrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Wperrselect> for bool {
    #[inline(always)]
    fn from(variant: Wperrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `WPERR` reader - Write Protection Error Interrupt Enable"]
pub type WperrR = crate::BitReader<Wperrselect>;
impl WperrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Wperrselect {
        match self.bits {
            false => Wperrselect::_0,
            true => Wperrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Wperrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Wperrselect::_1
    }
}
#[doc = "Field `WPERR` writer - Write Protection Error Interrupt Enable"]
pub type WperrW<'a, REG> = crate::BitWriter<'a, REG, Wperrselect>;
impl<'a, REG> WperrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Wperrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Wperrselect::_1)
    }
}
#[doc = "NVMOP Error Interrupt Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Operrselect> for bool {
    #[inline(always)]
    fn from(variant: Operrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `OPERR` reader - NVMOP Error Interrupt Enable"]
pub type OperrR = crate::BitReader<Operrselect>;
impl OperrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Operrselect {
        match self.bits {
            false => Operrselect::_0,
            true => Operrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Operrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Operrselect::_1
    }
}
#[doc = "Field `OPERR` writer - NVMOP Error Interrupt Enable"]
pub type OperrW<'a, REG> = crate::BitWriter<'a, REG, Operrselect>;
impl<'a, REG> OperrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Operrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Operrselect::_1)
    }
}
#[doc = "High Temperature Detect Error Interrupt Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Htdpgmselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Htdpgmselect> for bool {
    #[inline(always)]
    fn from(variant: Htdpgmselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `HTDPGM` reader - High Temperature Detect Error Interrupt Enable"]
pub type HtdpgmR = crate::BitReader<Htdpgmselect>;
impl HtdpgmR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Htdpgmselect {
        match self.bits {
            false => Htdpgmselect::_0,
            true => Htdpgmselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Htdpgmselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Htdpgmselect::_1
    }
}
#[doc = "Field `HTDPGM` writer - High Temperature Detect Error Interrupt Enable"]
pub type HtdpgmW<'a, REG> = crate::BitWriter<'a, REG, Htdpgmselect>;
impl<'a, REG> HtdpgmW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Htdpgmselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Htdpgmselect::_1)
    }
}
#[doc = "Reset or Brown Out Detect Error Interrupt Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rsterrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Rsterrselect> for bool {
    #[inline(always)]
    fn from(variant: Rsterrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `RSTERR` reader - Reset or Brown Out Detect Error Interrupt Enable"]
pub type RsterrR = crate::BitReader<Rsterrselect>;
impl RsterrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Rsterrselect {
        match self.bits {
            false => Rsterrselect::_0,
            true => Rsterrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Rsterrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Rsterrselect::_1
    }
}
#[doc = "Field `RSTERR` writer - Reset or Brown Out Detect Error Interrupt Enable"]
pub type RsterrW<'a, REG> = crate::BitWriter<'a, REG, Rsterrselect>;
impl<'a, REG> RsterrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Rsterrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Rsterrselect::_1)
    }
}
#[doc = "Write Error Interrupt Enable\n\nValue on reset: 0"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrerrselect {
    #[doc = "0: Interrupt Disabled"]
    _0 = 0,
    #[doc = "1: Interrupt Enabled"]
    _1 = 1,
}
impl From<Wrerrselect> for bool {
    #[inline(always)]
    fn from(variant: Wrerrselect) -> Self {
        variant as u8 != 0
    }
}
#[doc = "Field `WRERR` reader - Write Error Interrupt Enable"]
pub type WrerrR = crate::BitReader<Wrerrselect>;
impl WrerrR {
    #[doc = "Get enumerated values variant"]
    #[inline(always)]
    pub const fn variant(&self) -> Wrerrselect {
        match self.bits {
            false => Wrerrselect::_0,
            true => Wrerrselect::_1,
        }
    }
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn is_0(&self) -> bool {
        *self == Wrerrselect::_0
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn is_1(&self) -> bool {
        *self == Wrerrselect::_1
    }
}
#[doc = "Field `WRERR` writer - Write Error Interrupt Enable"]
pub type WrerrW<'a, REG> = crate::BitWriter<'a, REG, Wrerrselect>;
impl<'a, REG> WrerrW<'a, REG>
where
    REG: crate::Writable + crate::RegisterSpec,
{
    #[doc = "Interrupt Disabled"]
    #[inline(always)]
    pub fn _0(self) -> &'a mut crate::W<REG> {
        self.variant(Wrerrselect::_0)
    }
    #[doc = "Interrupt Enabled"]
    #[inline(always)]
    pub fn _1(self) -> &'a mut crate::W<REG> {
        self.variant(Wrerrselect::_1)
    }
}
impl R {
    #[doc = "Bit 0 - NVM Operation Done Interrupt Set Enable"]
    #[inline(always)]
    pub fn done(&self) -> DoneR {
        DoneR::new((self.bits & 1) != 0)
    }
    #[doc = "Bit 1 - Key Error Interrupt Set Enable"]
    #[inline(always)]
    pub fn keyerr(&self) -> KeyerrR {
        KeyerrR::new(((self.bits >> 1) & 1) != 0)
    }
    #[doc = "Bit 2 - Configuration Error Interrupt Set Enable"]
    #[inline(always)]
    pub fn cfgerr(&self) -> CfgerrR {
        CfgerrR::new(((self.bits >> 2) & 1) != 0)
    }
    #[doc = "Bit 3 - FIFO Underrun during Row Write Interrupt Set Enable"]
    #[inline(always)]
    pub fn fifoerr(&self) -> FifoerrR {
        FifoerrR::new(((self.bits >> 3) & 1) != 0)
    }
    #[doc = "Bit 4 - AHB Bus Error during Row Write Interrupt Enable"]
    #[inline(always)]
    pub fn buserr(&self) -> BuserrR {
        BuserrR::new(((self.bits >> 4) & 1) != 0)
    }
    #[doc = "Bit 5 - Write Protection Error Interrupt Enable"]
    #[inline(always)]
    pub fn wperr(&self) -> WperrR {
        WperrR::new(((self.bits >> 5) & 1) != 0)
    }
    #[doc = "Bit 6 - NVMOP Error Interrupt Enable"]
    #[inline(always)]
    pub fn operr(&self) -> OperrR {
        OperrR::new(((self.bits >> 6) & 1) != 0)
    }
    #[doc = "Bit 8 - High Temperature Detect Error Interrupt Enable"]
    #[inline(always)]
    pub fn htdpgm(&self) -> HtdpgmR {
        HtdpgmR::new(((self.bits >> 8) & 1) != 0)
    }
    #[doc = "Bit 12 - Reset or Brown Out Detect Error Interrupt Enable"]
    #[inline(always)]
    pub fn rsterr(&self) -> RsterrR {
        RsterrR::new(((self.bits >> 12) & 1) != 0)
    }
    #[doc = "Bit 13 - Write Error Interrupt Enable"]
    #[inline(always)]
    pub fn wrerr(&self) -> WrerrR {
        WrerrR::new(((self.bits >> 13) & 1) != 0)
    }
}
impl W {
    #[doc = "Bit 0 - NVM Operation Done Interrupt Set Enable"]
    #[inline(always)]
    pub fn done(&mut self) -> DoneW<'_, IntensetSpec> {
        DoneW::new(self, 0)
    }
    #[doc = "Bit 1 - Key Error Interrupt Set Enable"]
    #[inline(always)]
    pub fn keyerr(&mut self) -> KeyerrW<'_, IntensetSpec> {
        KeyerrW::new(self, 1)
    }
    #[doc = "Bit 2 - Configuration Error Interrupt Set Enable"]
    #[inline(always)]
    pub fn cfgerr(&mut self) -> CfgerrW<'_, IntensetSpec> {
        CfgerrW::new(self, 2)
    }
    #[doc = "Bit 3 - FIFO Underrun during Row Write Interrupt Set Enable"]
    #[inline(always)]
    pub fn fifoerr(&mut self) -> FifoerrW<'_, IntensetSpec> {
        FifoerrW::new(self, 3)
    }
    #[doc = "Bit 4 - AHB Bus Error during Row Write Interrupt Enable"]
    #[inline(always)]
    pub fn buserr(&mut self) -> BuserrW<'_, IntensetSpec> {
        BuserrW::new(self, 4)
    }
    #[doc = "Bit 5 - Write Protection Error Interrupt Enable"]
    #[inline(always)]
    pub fn wperr(&mut self) -> WperrW<'_, IntensetSpec> {
        WperrW::new(self, 5)
    }
    #[doc = "Bit 6 - NVMOP Error Interrupt Enable"]
    #[inline(always)]
    pub fn operr(&mut self) -> OperrW<'_, IntensetSpec> {
        OperrW::new(self, 6)
    }
    #[doc = "Bit 8 - High Temperature Detect Error Interrupt Enable"]
    #[inline(always)]
    pub fn htdpgm(&mut self) -> HtdpgmW<'_, IntensetSpec> {
        HtdpgmW::new(self, 8)
    }
    #[doc = "Bit 12 - Reset or Brown Out Detect Error Interrupt Enable"]
    #[inline(always)]
    pub fn rsterr(&mut self) -> RsterrW<'_, IntensetSpec> {
        RsterrW::new(self, 12)
    }
    #[doc = "Bit 13 - Write Error Interrupt Enable"]
    #[inline(always)]
    pub fn wrerr(&mut self) -> WrerrW<'_, IntensetSpec> {
        WrerrW::new(self, 13)
    }
}
#[doc = "Interrupt Enable Set REGISTER\n\nYou can [`read`](crate::Reg::read) this register and get [`intenset::R`](R). You can [`reset`](crate::Reg::reset), [`write`](crate::Reg::write), [`write_with_zero`](crate::Reg::write_with_zero) this register using [`intenset::W`](W). You can also [`modify`](crate::Reg::modify) this register. See [API](https://docs.rs/svd2rust/#read--modify--write-api)."]
pub struct IntensetSpec;
impl crate::RegisterSpec for IntensetSpec {
    type Ux = u32;
}
#[doc = "`read()` method returns [`intenset::R`](R) reader structure"]
impl crate::Readable for IntensetSpec {}
#[doc = "`write(|w| ..)` method takes [`intenset::W`](W) writer structure"]
impl crate::Writable for IntensetSpec {
    type Safety = crate::Unsafe;
}
#[doc = "`reset()` method sets INTENSET to value 0"]
impl crate::Resettable for IntensetSpec {}
