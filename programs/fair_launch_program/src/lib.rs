//! Fair Launch program — v2 (hardened, layout-compatible with the deployed v1).
//!
//! Compatibility contract: `PlatformConfig`, `FairLaunch` and `UserMints` keep their exact v1
//! layouts. New security state lives in a separate PDA (`GraduationState`), so all existing
//! accounts remain valid and no migration or new program ID is required.
use anchor_lang::prelude::*;
use anchor_spl::associated_token::get_associated_token_address;
use anchor_spl::token::{self, Burn, Mint, MintTo, Token, TokenAccount, Transfer};

declare_id!("2NWX2Tn5ywkAEUiHxPm5Y28vQAghrDzHcMe78fv2NYye");

/// Wrapped XNT (native mint) on X1.
pub const XNT_MINT: Pubkey = pubkey!("So11111111111111111111111111111111111111112");
/// xDEX AMM program — executable, owns the AMM config account (verified via RPC, see docs/audit).
pub const XDEX_PROGRAM_ID: Pubkey = pubkey!("sEsYH97wqmfnkzHedjNcw3zyJdPvUmsa9AixhS4b4fN");
/// xDEX AMM config used for Fair Launch pools.
pub const XDEX_AMM_CONFIG: Pubkey = pubkey!("2eFPWosizV6nSAGeSvi5tRgXLoqhjnSesra23ALA248c");
/// xDEX pool-creation fee receiver (as used by the existing on-chain UN pool creation).
pub const XDEX_CREATE_POOL_FEE: Pubkey = pubkey!("SKc6b6zAv2kkB9EtitjppbzPVR48bCMfRtE5B8KDuF1");
/// Liquidity Lock program (deployed, executable).
pub const LOCK_PROGRAM_ID: Pubkey = pubkey!("BLM1UpG3ZJQnini6sG3oqznTQnsZCCuPUaLDVHEH4Ka1");
/// sha256("global:initialize_lock")[..8]
pub const LOCK_INIT_DISC: [u8; 8] = [0xb6, 0xd6, 0xc3, 0x69, 0x3a, 0x49, 0x51, 0x7c];
/// sha256("global:initialize")[..8] — xDEX (Raydium-CPMM-style) pool initialize
pub const XDEX_INIT_DISC: [u8; 8] = [0xaf, 0xaf, 0x6d, 0x1f, 0x0d, 0x98, 0x9b, 0xed];
/// Metaplex Token Metadata program (deployed + executable on X1 mainnet, verified via RPC).
pub const MPL_METADATA_ID: Pubkey = pubkey!("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
pub const PLATFORM_LOCK_SECONDS: i64 = 90 * 86_400;
/// Offsets of token0_mint / token1_mint inside an xDEX PoolState account (8 + 5*32, 8 + 6*32).
const POOL_TOKEN0_OFFSET: usize = 8 + 5 * 32;
const POOL_TOKEN1_OFFSET: usize = 8 + 6 * 32;

#[program]
pub mod fair_launch_program {
    use super::*;

    /// Initialize platform config (one-time, admin only)
    pub fn initialize_platform_config(
        ctx: Context<InitializePlatformConfig>,
    ) -> Result<()> {
        let config = &mut ctx.accounts.platform_config;
        
        config.admin = ctx.accounts.admin.key();
        
        // Initial values (XNT = $1)
        config.mint_price = 14_040; // 0.00001404 XNT in lamports
        config.target_xnt = 11_232_000_000_000; // 11,232 XNT in lamports
        config.creation_fee = 1_000_000_000; // 1 XNT in lamports
        
        // Safety limits (10x range)
        config.min_mint_price = 1_404; // 10x lower
        config.max_mint_price = 140_400; // 10x higher
        config.min_target_xnt = 1_123_200_000_000; // 10x lower
        config.max_target_xnt = 112_320_000_000_000; // 10x higher
        config.min_creation_fee = 100_000_000; // 0.1 XNT
        config.max_creation_fee = 10_000_000_000; // 10 XNT
        
        config.bump = ctx.bumps.platform_config;
        
        msg!("Platform config initialized");
        msg!("Admin: {}", config.admin);
        msg!("Mint price: {} lamports", config.mint_price);
        msg!("Target XNT: {} lamports", config.target_xnt);
        
        Ok(())
    }

    /// Update platform config (admin only)
    pub fn update_platform_config(
        ctx: Context<UpdatePlatformConfig>,
        new_mint_price: Option<u64>,
        new_target_xnt: Option<u64>,
        new_creation_fee: Option<u64>,
    ) -> Result<()> {
        let config = &mut ctx.accounts.platform_config;
        
        // Validate admin
        require!(
            ctx.accounts.admin.key() == config.admin,
            ErrorCode::Unauthorized
        );
        
        // Update mint_price if provided
        if let Some(price) = new_mint_price {
            require!(
                price >= config.min_mint_price && price <= config.max_mint_price,
                ErrorCode::PriceOutOfRange
            );
            
            let old_price = config.mint_price;
            config.mint_price = price;
            
            msg!("Mint price updated: {} -> {} lamports", old_price, price);
        }
        
        // Update target_xnt if provided
        if let Some(target) = new_target_xnt {
            require!(
                target >= config.min_target_xnt && target <= config.max_target_xnt,
                ErrorCode::TargetOutOfRange
            );
            
            let old_target = config.target_xnt;
            config.target_xnt = target;
            
            msg!("Target XNT updated: {} -> {} lamports", old_target, target);
        }
        
        // Update creation_fee if provided
        if let Some(fee) = new_creation_fee {
            require!(
                fee >= config.min_creation_fee && fee <= config.max_creation_fee,
                ErrorCode::FeeOutOfRange
            );
            
            let old_fee = config.creation_fee;
            config.creation_fee = fee;
            
            msg!("Creation fee updated: {} -> {} lamports", old_fee, fee);
        }
        
        emit!(ConfigUpdatedEvent {
            admin: config.admin,
            mint_price: config.mint_price,
            target_xnt: config.target_xnt,
            creation_fee: config.creation_fee,
            timestamp: Clock::get()?.unix_timestamp,
        });
        
        Ok(())
    }

/// Update safety limits (admin only)
    /// Allows adjusting min/max bounds for price, target, and fees
    pub fn update_safety_limits(
        ctx: Context<UpdatePlatformConfig>,
        new_min_target_xnt: Option<u64>,
        new_max_target_xnt: Option<u64>,
        new_min_mint_price: Option<u64>,
        new_max_mint_price: Option<u64>,
    ) -> Result<()> {
        let config = &mut ctx.accounts.platform_config;
        
        // Validate admin
        require!(
            ctx.accounts.admin.key() == config.admin,
            ErrorCode::Unauthorized
        );
        
        // Update min_target_xnt if provided
        if let Some(min_target) = new_min_target_xnt {
            let old_min = config.min_target_xnt;
            config.min_target_xnt = min_target;
            msg!("Min target XNT updated: {} -> {} lamports", old_min, min_target);
        }
        
        // Update max_target_xnt if provided
        if let Some(max_target) = new_max_target_xnt {
            let old_max = config.max_target_xnt;
            config.max_target_xnt = max_target;
            msg!("Max target XNT updated: {} -> {} lamports", old_max, max_target);
        }
        
        // Update min_mint_price if provided
        if let Some(min_price) = new_min_mint_price {
            let old_min = config.min_mint_price;
            config.min_mint_price = min_price;
            msg!("Min mint price updated: {} -> {} lamports", old_min, min_price);
        }
        
        // Update max_mint_price if provided
        if let Some(max_price) = new_max_mint_price {
            let old_max = config.max_mint_price;
            config.max_mint_price = max_price;
            msg!("Max mint price updated: {} -> {} lamports", old_max, max_price);
        }
        
        require!(config.min_target_xnt <= config.max_target_xnt, ErrorCode::InvalidLimitRange);
        require!(config.min_mint_price <= config.max_mint_price, ErrorCode::InvalidLimitRange);
        Ok(())
    }


    /// Initialize a new fair launch token. Enforces the platform creation fee (native XNT).
    pub fn initialize(
        ctx: Context<Initialize>,
        name: String,
        symbol: String,
        max_per_wallet: u64,
    ) -> Result<()> {
        require!(max_per_wallet == 0 || (max_per_wallet >= 1_000 && max_per_wallet <= 100_000), ErrorCode::InvalidMaxPerWallet);
        require!(name.len() <= 32, ErrorCode::NameTooLong);
        require!(symbol.len() <= 10, ErrorCode::SymbolTooLong);

        let config = &ctx.accounts.platform_config;

        // Creation fee: enforced on-chain, paid to the platform admin wallet.
        if config.creation_fee > 0 {
            anchor_lang::system_program::transfer(
                CpiContext::new(
                    ctx.accounts.system_program.to_account_info(),
                    anchor_lang::system_program::Transfer {
                        from: ctx.accounts.authority.to_account_info(),
                        to: ctx.accounts.fee_receiver.to_account_info(),
                    },
                ),
                config.creation_fee,
            )?;
        }

        let fair_launch = &mut ctx.accounts.fair_launch;
        fair_launch.authority = ctx.accounts.authority.key();
        fair_launch.token_mint = ctx.accounts.token_mint.key();
        fair_launch.name = name;
        fair_launch.symbol = symbol;

        // FIXED token distribution (PERMANENT) — 80 / 15 / 3 / 2
        fair_launch.total_supply = 1_000_000_000;
        fair_launch.public_supply = 800_000_000;
        fair_launch.liquidity_supply = 150_000_000;
        fair_launch.platform_supply = 30_000_000;
        fair_launch.burn_supply = 20_000_000;

        fair_launch.mint_price = config.mint_price;
        fair_launch.target_xnt = config.target_xnt;
        fair_launch.max_per_wallet = max_per_wallet;

        // FIXED revenue splits (PERMANENT) — 5 / 3 / 92
        fair_launch.creator_xnt_percent = 5;
        fair_launch.platform_xnt_percent = 3;
        fair_launch.pool_xnt_percent = 92;

        fair_launch.total_minted = 0;
        fair_launch.xnt_collected = 0;
        fair_launch.graduated = false;
        fair_launch.pool_created = false;
        fair_launch.xdex_pool_address = None;
        fair_launch.bump = ctx.bumps.fair_launch;
        Ok(())
    }

    /// Mint tokens by paying XNT (100% to the canonical escrow ATA).
    pub fn mint_tokens(ctx: Context<MintTokens>, amount: u64) -> Result<()> {
        let fair_launch = &mut ctx.accounts.fair_launch;
        require!(amount > 0, ErrorCode::InvalidAmount);
        require!(!fair_launch.graduated, ErrorCode::AlreadyGraduated);

        let new_total = fair_launch.total_minted.checked_add(amount).ok_or(ErrorCode::MathOverflow)?;
        require!(new_total <= fair_launch.public_supply, ErrorCode::InsufficientSupply);

        let user_mints = &mut ctx.accounts.user_mints;
        if user_mints.amount_minted == 0 && user_mints.user == Pubkey::default() {
            user_mints.user = ctx.accounts.user.key();
            user_mints.fair_launch = fair_launch.key();
        }
        let new_user_total = user_mints.amount_minted.checked_add(amount).ok_or(ErrorCode::MathOverflow)?;
        if fair_launch.max_per_wallet > 0 {
            require!(new_user_total <= fair_launch.max_per_wallet, ErrorCode::ExceedsWalletLimit);
        }

        let xnt_cost = u64::try_from(
            (amount as u128).checked_mul(fair_launch.mint_price as u128).ok_or(ErrorCode::MathOverflow)?,
        )
        .map_err(|_| ErrorCode::MathOverflow)?;

        token::transfer(
            CpiContext::new(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.user_xnt_account.to_account_info(),
                    to: ctx.accounts.escrow_xnt_account.to_account_info(),
                    authority: ctx.accounts.user.to_account_info(),
                },
            ),
            xnt_cost,
        )?;

        let seeds: &[&[u8]] = &[b"fair_launch", fair_launch.token_mint.as_ref(), &[fair_launch.bump]];
        token::mint_to(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                MintTo {
                    mint: ctx.accounts.token_mint.to_account_info(),
                    to: ctx.accounts.user_token_account.to_account_info(),
                    authority: fair_launch.to_account_info(),
                },
                &[seeds],
            ),
            amount,
        )?;

        fair_launch.total_minted = new_total;
        fair_launch.xnt_collected = fair_launch.xnt_collected.checked_add(xnt_cost).ok_or(ErrorCode::MathOverflow)?;
        user_mints.amount_minted = new_user_total;
        user_mints.total_spent = user_mints.total_spent.checked_add(xnt_cost).ok_or(ErrorCode::MathOverflow)?;

        if fair_launch.total_minted >= fair_launch.public_supply {
            fair_launch.graduated = true;
            emit!(GraduationEvent {
                token_mint: fair_launch.token_mint,
                total_xnt: fair_launch.xnt_collected,
                creator: fair_launch.authority,
                timestamp: Clock::get()?.unix_timestamp,
            });
        }
        Ok(())
    }


    /// Creates the on-chain Metaplex metadata for the launch token (name, symbol, image/JSON URI).
    /// The mint authority is the fair_launch PDA, so only this program can sign the Metaplex CPI.
    /// Creator-only, name/symbol must equal the launch's, one-shot (Metaplex rejects a second creation).
    pub fn create_token_metadata(ctx: Context<CreateTokenMetadata>, uri: String) -> Result<()> {
        require!(uri.len() <= 200, ErrorCode::UriTooLong);
        let fl = &ctx.accounts.fair_launch;
        // Borsh: CreateMetadataAccountV3 { data: DataV2{name,symbol,uri,fee=0,creators=None,collection=None,uses=None}, is_mutable=true, collection_details=None }
        let mut d: Vec<u8> = vec![33];
        for s in [fl.name.as_str(), fl.symbol.as_str(), uri.as_str()] {
            d.extend((s.len() as u32).to_le_bytes());
            d.extend(s.as_bytes());
        }
        d.extend(0u16.to_le_bytes()); // seller_fee_basis_points
        d.extend([0u8, 0u8, 0u8]);    // creators / collection / uses = None
        d.push(1);                    // is_mutable
        d.push(0);                    // collection_details = None
        use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
        let a = &ctx.accounts;
        let ix = Instruction {
            program_id: MPL_METADATA_ID,
            accounts: vec![
                AccountMeta::new(a.metadata.key(), false),
                AccountMeta::new_readonly(a.token_mint.key(), false),
                AccountMeta::new_readonly(a.fair_launch.key(), true), // mint authority (PDA signer)
                AccountMeta::new(a.creator.key(), true),              // payer
                AccountMeta::new_readonly(a.creator.key(), true),     // update authority = creator
                AccountMeta::new_readonly(a.system_program.key(), false),
                AccountMeta::new_readonly(a.rent.key(), false),
            ],
            data: d,
        };
        let seeds: &[&[u8]] = &[b"fair_launch", fl.token_mint.as_ref(), &[fl.bump]];
        anchor_lang::solana_program::program::invoke_signed(&ix, &[
            a.metadata.to_account_info(), a.token_mint.to_account_info(), a.fair_launch.to_account_info(),
            a.creator.to_account_info(), a.system_program.to_account_info(), a.rent.to_account_info(),
            a.metadata_program.to_account_info(),
        ], &[seeds])?;
        Ok(())
    }

    /// Graduation payout (admin only, exactly once per launch).
    /// Pays creator 5% and platform 3%, mints platform tokens and LOCKS them for 90 days through the
    /// Liquidity Lock program, mints and burns the 2% burn allocation.
    pub fn graduate(ctx: Context<Graduate>) -> Result<()> {
        let fair_launch = &mut ctx.accounts.fair_launch;
        require!(fair_launch.graduated, ErrorCode::NotReadyToGraduate);
        require!(!fair_launch.pool_created, ErrorCode::AlreadyProcessed);

        // `grad_state` is `init` (fails if it already exists) AND flag-checked.
        let state = &mut ctx.accounts.grad_state;
        require!(!state.payout_executed, ErrorCode::PayoutAlreadyExecuted);
        state.fair_launch = fair_launch.key();
        state.payout_executed = true;
        state.bump = ctx.bumps.grad_state;

        let (creator_xnt, platform_xnt, _pool_xnt) = split_xnt(fair_launch)?;
        let seeds: &[&[u8]] = &[b"fair_launch", fair_launch.token_mint.as_ref(), &[fair_launch.bump]];
        let signer = &[seeds];
        let tp = ctx.accounts.token_program.to_account_info();

        token::transfer(
            CpiContext::new_with_signer(tp.clone(), Transfer {
                from: ctx.accounts.escrow_xnt_account.to_account_info(),
                to: ctx.accounts.creator_xnt_account.to_account_info(),
                authority: fair_launch.to_account_info(),
            }, signer),
            creator_xnt,
        )?;
        token::transfer(
            CpiContext::new_with_signer(tp.clone(), Transfer {
                from: ctx.accounts.escrow_xnt_account.to_account_info(),
                to: ctx.accounts.platform_xnt_account.to_account_info(),
                authority: fair_launch.to_account_info(),
            }, signer),
            platform_xnt,
        )?;

        // Platform tokens: mint to the admin's account, then lock via CPI (real lock, not a log line).
        token::mint_to(
            CpiContext::new_with_signer(tp.clone(), MintTo {
                mint: ctx.accounts.token_mint.to_account_info(),
                to: ctx.accounts.platform_token_account.to_account_info(),
                authority: fair_launch.to_account_info(),
            }, signer),
            fair_launch.platform_supply,
        )?;
        let unlock_time = Clock::get()?.unix_timestamp.checked_add(PLATFORM_LOCK_SECONDS).ok_or(ErrorCode::MathOverflow)?;
        let mut data = LOCK_INIT_DISC.to_vec();
        data.extend_from_slice(&fair_launch.platform_supply.to_le_bytes());
        data.extend_from_slice(&unlock_time.to_le_bytes());
        use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
        let ix = Instruction {
            program_id: LOCK_PROGRAM_ID,
            accounts: vec![
                AccountMeta::new(ctx.accounts.lock.key(), false),
                AccountMeta::new(ctx.accounts.lock_token_account.key(), true),
                AccountMeta::new(ctx.accounts.admin.key(), true),
                AccountMeta::new_readonly(ctx.accounts.admin.key(), false),
                AccountMeta::new_readonly(ctx.accounts.token_mint.key(), false),
                AccountMeta::new(ctx.accounts.platform_token_account.key(), false),
                AccountMeta::new_readonly(ctx.accounts.token_program.key(), false),
                AccountMeta::new_readonly(ctx.accounts.system_program.key(), false),
                AccountMeta::new_readonly(ctx.accounts.rent.key(), false),
            ],
            data,
        };
        anchor_lang::solana_program::program::invoke(&ix, &[
            ctx.accounts.lock.to_account_info(),
            ctx.accounts.lock_token_account.to_account_info(),
            ctx.accounts.admin.to_account_info(),
            ctx.accounts.token_mint.to_account_info(),
            ctx.accounts.platform_token_account.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
            ctx.accounts.system_program.to_account_info(),
            ctx.accounts.rent.to_account_info(),
            ctx.accounts.lock_program.to_account_info(),
        ])?;
        state.platform_locked = true;

        // Burn allocation (2%): mint then burn from the PDA-owned staging account.
        token::mint_to(
            CpiContext::new_with_signer(tp.clone(), MintTo {
                mint: ctx.accounts.token_mint.to_account_info(),
                to: ctx.accounts.burn_token_account.to_account_info(),
                authority: fair_launch.to_account_info(),
            }, signer),
            fair_launch.burn_supply,
        )?;
        token::burn(
            CpiContext::new_with_signer(tp, Burn {
                mint: ctx.accounts.token_mint.to_account_info(),
                from: ctx.accounts.burn_token_account.to_account_info(),
                authority: fair_launch.to_account_info(),
            }, signer),
            fair_launch.burn_supply,
        )?;

        emit!(PoolReadyEvent {
            token_mint: fair_launch.token_mint,
            pool_xnt: _pool_xnt,
            pool_tokens: fair_launch.liquidity_supply,
            creator: fair_launch.authority,
            platform_token_unlock_time: unlock_time,
            timestamp: Clock::get()?.unix_timestamp,
        });
        Ok(())
    }

    /// Create the xDEX pool from escrow funds (admin only). Amounts are derived on-chain, the xDEX
    /// program is pinned, and ALL LP tokens are burned in the same transaction (permanent liquidity).
    pub fn create_xdex_pool(ctx: Context<CreateXdexPool>, open_time: u64) -> Result<()> {
        let fair_launch = &mut ctx.accounts.fair_launch;
        let state = &mut ctx.accounts.grad_state;
        require!(fair_launch.graduated, ErrorCode::NotGraduated);
        require!(state.payout_executed, ErrorCode::PayoutNotExecuted);
        require!(!fair_launch.pool_created && !state.pool_seeded, ErrorCode::AlreadyProcessed);
        state.pool_seeded = true;

        // Mint ordering: xDEX requires token0 < token1; the pair must be exactly {XNT, launch token}.
        let t0 = ctx.accounts.token0_mint.key();
        let t1 = ctx.accounts.token1_mint.key();
        require!(t0 < t1, ErrorCode::InvalidMintOrder);
        let xnt_is_0 = t0 == XNT_MINT && t1 == fair_launch.token_mint;
        let xnt_is_1 = t1 == XNT_MINT && t0 == fair_launch.token_mint;
        require!(xnt_is_0 || xnt_is_1, ErrorCode::InvalidTokenAccount);

        let (_c, _p, pool_xnt) = split_xnt(fair_launch)?;
        let pool_tokens = fair_launch.liquidity_supply;
        let (amt0, amt1) = if xnt_is_0 { (pool_xnt, pool_tokens) } else { (pool_tokens, pool_xnt) };
        let (xnt_acct, tok_acct) = if xnt_is_0 {
            (ctx.accounts.creator_token0.to_account_info(), ctx.accounts.creator_token1.to_account_info())
        } else {
            (ctx.accounts.creator_token1.to_account_info(), ctx.accounts.creator_token0.to_account_info())
        };

        let seeds: &[&[u8]] = &[b"fair_launch", fair_launch.token_mint.as_ref(), &[fair_launch.bump]];
        let signer = &[seeds];
        token::transfer(
            CpiContext::new_with_signer(ctx.accounts.token_program.to_account_info(), Transfer {
                from: ctx.accounts.escrow_xnt_account.to_account_info(),
                to: xnt_acct,
                authority: fair_launch.to_account_info(),
            }, signer),
            pool_xnt,
        )?;
        token::mint_to(
            CpiContext::new_with_signer(ctx.accounts.token_program.to_account_info(), MintTo {
                mint: ctx.accounts.launch_token_mint.to_account_info(),
                to: tok_acct,
                authority: fair_launch.to_account_info(),
            }, signer),
            pool_tokens,
        )?;

        // CPI: xDEX initialize(init_amount_0, init_amount_1, open_time)
        let mut data = XDEX_INIT_DISC.to_vec();
        data.extend_from_slice(&amt0.to_le_bytes());
        data.extend_from_slice(&amt1.to_le_bytes());
        data.extend_from_slice(&open_time.to_le_bytes());
        use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
        let a = &ctx.accounts;
        let tp = a.token_program.key();
        let ix = Instruction {
            program_id: XDEX_PROGRAM_ID,
            accounts: vec![
                AccountMeta::new(a.payer.key(), true),
                AccountMeta::new_readonly(a.amm_config.key(), false),
                AccountMeta::new_readonly(a.xdex_authority.key(), false),
                AccountMeta::new(a.pool_state.key(), false),
                AccountMeta::new_readonly(a.token0_mint.key(), false),
                AccountMeta::new_readonly(a.token1_mint.key(), false),
                AccountMeta::new(a.lp_mint.key(), false),
                AccountMeta::new(a.creator_token0.key(), false),
                AccountMeta::new(a.creator_token1.key(), false),
                AccountMeta::new(a.creator_lp_token.key(), false),
                AccountMeta::new(a.token0_vault.key(), false),
                AccountMeta::new(a.token1_vault.key(), false),
                AccountMeta::new(a.create_pool_fee.key(), false),
                AccountMeta::new(a.observation_state.key(), false),
                AccountMeta::new_readonly(tp, false),
                AccountMeta::new_readonly(tp, false),
                AccountMeta::new_readonly(tp, false),
                AccountMeta::new_readonly(a.associated_token_program.key(), false),
                AccountMeta::new_readonly(a.system_program.key(), false),
                AccountMeta::new_readonly(a.rent.key(), false),
            ],
            data,
        };
        anchor_lang::solana_program::program::invoke(&ix, &[
            a.payer.to_account_info(), a.amm_config.to_account_info(), a.xdex_authority.to_account_info(),
            a.pool_state.to_account_info(), a.token0_mint.to_account_info(), a.token1_mint.to_account_info(),
            a.lp_mint.to_account_info(), a.creator_token0.to_account_info(), a.creator_token1.to_account_info(),
            a.creator_lp_token.to_account_info(), a.token0_vault.to_account_info(), a.token1_vault.to_account_info(),
            a.create_pool_fee.to_account_info(), a.observation_state.to_account_info(),
            a.token_program.to_account_info(), a.associated_token_program.to_account_info(),
            a.system_program.to_account_info(), a.rent.to_account_info(), a.xdex_program.to_account_info(),
        ])?;

        // Post-conditions: the pool is owned by xDEX and its vaults hold exactly the seeded amounts.
        require!(*a.pool_state.owner == XDEX_PROGRAM_ID, ErrorCode::InvalidXdexProgram);
        let v0 = read_token_account(&a.token0_vault)?;
        let v1 = read_token_account(&a.token1_vault)?;
        require!(v0.mint == t0 && v1.mint == t1 && v0.amount == amt0 && v1.amount == amt1, ErrorCode::PoolVerificationFailed);
        require!(read_pool_mints(&a.pool_state)? == (t0, t1), ErrorCode::PoolVerificationFailed);

        // LP policy: burn 100% of the LP tokens received (documented commitment: "LP tokens burned").
        let lp = read_token_account(&a.creator_lp_token)?;
        require!(lp.mint == a.lp_mint.key() && lp.owner == a.payer.key(), ErrorCode::InvalidTokenAccount);
        if lp.amount > 0 {
            token::burn(
                CpiContext::new(a.token_program.to_account_info(), Burn {
                    mint: a.lp_mint.to_account_info(),
                    from: a.creator_lp_token.to_account_info(),
                    authority: a.payer.to_account_info(),
                }),
                lp.amount,
            )?;
        }
        let state = &mut ctx.accounts.grad_state;
        state.lp_burned = true;
        let fair_launch = &mut ctx.accounts.fair_launch;
        fair_launch.pool_created = true;
        fair_launch.xdex_pool_address = Some(ctx.accounts.pool_state.key());
        emit!(PoolCreatedEvent {
            token_mint: fair_launch.token_mint,
            pool_address: ctx.accounts.pool_state.key(),
            timestamp: Clock::get()?.unix_timestamp,
        });
        Ok(())
    }

    /// Record an externally created pool (recovery path). Admin only; the pool must exist, be owned
    /// by xDEX and pair XNT with this launch's mint. Never accepts an unverified address.
    pub fn mark_pool_created(ctx: Context<MarkPoolCreated>, pool_address: Pubkey) -> Result<()> {
        let fair_launch = &mut ctx.accounts.fair_launch;
        require!(fair_launch.graduated, ErrorCode::NotGraduated);
        require!(!fair_launch.pool_created, ErrorCode::AlreadyProcessed);
        require!(ctx.accounts.pool_state.key() == pool_address, ErrorCode::InvalidTokenAccount);
        require!(*ctx.accounts.pool_state.owner == XDEX_PROGRAM_ID, ErrorCode::InvalidXdexProgram);
        let (m0, m1) = read_pool_mints(&ctx.accounts.pool_state)?;
        let ok = (m0 == XNT_MINT && m1 == fair_launch.token_mint) || (m1 == XNT_MINT && m0 == fair_launch.token_mint);
        require!(ok, ErrorCode::PoolVerificationFailed);
        fair_launch.pool_created = true;
        fair_launch.xdex_pool_address = Some(pool_address);
        emit!(PoolCreatedEvent {
            token_mint: fair_launch.token_mint,
            pool_address,
            timestamp: Clock::get()?.unix_timestamp,
        });
        Ok(())
    }
}

fn split_xnt(fl: &FairLaunch) -> Result<(u64, u64, u64)> {
    let total = fl.xnt_collected as u128;
    let creator = (total * fl.creator_xnt_percent as u128 / 100) as u64;
    let platform = (total * fl.platform_xnt_percent as u128 / 100) as u64;
    let pool = fl.xnt_collected.checked_sub(creator).and_then(|x| x.checked_sub(platform)).ok_or(ErrorCode::MathOverflow)?;
    Ok((creator, platform, pool))
}

fn read_token_account(ai: &AccountInfo) -> Result<TokenAccount> {
    require!(*ai.owner == anchor_spl::token::ID, ErrorCode::InvalidTokenAccount);
    let data = ai.try_borrow_data()?;
    TokenAccount::try_deserialize(&mut &data[..])
}

fn read_pool_mints(ai: &AccountInfo) -> Result<(Pubkey, Pubkey)> {
    let data = ai.try_borrow_data()?;
    require!(data.len() >= POOL_TOKEN1_OFFSET + 32, ErrorCode::PoolVerificationFailed);
    let m0 = Pubkey::try_from(&data[POOL_TOKEN0_OFFSET..POOL_TOKEN0_OFFSET + 32]).map_err(|_| ErrorCode::PoolVerificationFailed)?;
    let m1 = Pubkey::try_from(&data[POOL_TOKEN1_OFFSET..POOL_TOKEN1_OFFSET + 32]).map_err(|_| ErrorCode::PoolVerificationFailed)?;
    Ok((m0, m1))
}

pub fn is_canonical_ata(token_account: &Pubkey, owner: &Pubkey, mint: &Pubkey) -> bool {
    *token_account == get_associated_token_address(owner, mint)
}

// ===== ACCOUNTS =====

#[derive(Accounts)]
pub struct InitializePlatformConfig<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(init, payer = admin, space = 8 + PlatformConfig::LEN, seeds = [b"platform_config"], bump)]
    pub platform_config: Account<'info, PlatformConfig>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct UpdatePlatformConfig<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [b"platform_config"], bump = platform_config.bump)]
    pub platform_config: Account<'info, PlatformConfig>,
}

#[derive(Accounts)]
pub struct Initialize<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(seeds = [b"platform_config"], bump = platform_config.bump)]
    pub platform_config: Account<'info, PlatformConfig>,
    #[account(init, payer = authority, space = 8 + FairLaunch::LEN, seeds = [b"fair_launch", token_mint.key().as_ref()], bump)]
    pub fair_launch: Account<'info, FairLaunch>,
    #[account(init, payer = authority, mint::decimals = 0, mint::authority = fair_launch)]
    pub token_mint: Account<'info, Mint>,
    /// Creation fee receiver — must be the platform admin wallet.
    /// CHECK: constrained to platform_config.admin
    #[account(mut, address = platform_config.admin @ ErrorCode::Unauthorized)]
    pub fee_receiver: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
    pub token_program: Program<'info, Token>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct MintTokens<'info> {
    #[account(mut)]
    pub user: Signer<'info>,
    #[account(mut, seeds = [b"fair_launch", token_mint.key().as_ref()], bump = fair_launch.bump)]
    pub fair_launch: Account<'info, FairLaunch>,
    #[account(mut, address = fair_launch.token_mint @ ErrorCode::InvalidTokenAccount)]
    pub token_mint: Account<'info, Mint>,
    #[account(init_if_needed, payer = user, space = 8 + UserMints::LEN, seeds = [b"user_mints", fair_launch.key().as_ref(), user.key().as_ref()], bump)]
    pub user_mints: Account<'info, UserMints>,
    #[account(mut, constraint = user_xnt_account.mint == XNT_MINT && user_xnt_account.owner == user.key() @ ErrorCode::InvalidTokenAccount)]
    pub user_xnt_account: Account<'info, TokenAccount>,
    /// Canonical escrow = ATA(fair_launch PDA, XNT)
    #[account(mut, constraint = is_canonical_ata(&escrow_xnt_account.key(), &fair_launch.key(), &XNT_MINT) @ ErrorCode::InvalidTokenAccount)]
    pub escrow_xnt_account: Account<'info, TokenAccount>,
    #[account(mut, constraint = user_token_account.mint == token_mint.key() && user_token_account.owner == user.key() @ ErrorCode::InvalidTokenAccount)]
    pub user_token_account: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Graduate<'info> {
    /// Platform admin: only the admin may trigger graduation payouts.
    #[account(mut, address = platform_config.admin @ ErrorCode::Unauthorized)]
    pub admin: Signer<'info>,
    #[account(seeds = [b"platform_config"], bump = platform_config.bump)]
    pub platform_config: Account<'info, PlatformConfig>,
    #[account(mut, seeds = [b"fair_launch", token_mint.key().as_ref()], bump = fair_launch.bump)]
    pub fair_launch: Account<'info, FairLaunch>,
    /// One-shot graduation state (sidecar PDA; keeps FairLaunch layout unchanged)
    #[account(init, payer = admin, space = 8 + GraduationState::LEN, seeds = [b"grad_state", fair_launch.key().as_ref()], bump)]
    pub grad_state: Account<'info, GraduationState>,
    #[account(mut, address = fair_launch.token_mint @ ErrorCode::InvalidTokenAccount)]
    pub token_mint: Account<'info, Mint>,
    #[account(mut, constraint = is_canonical_ata(&escrow_xnt_account.key(), &fair_launch.key(), &XNT_MINT) @ ErrorCode::InvalidTokenAccount)]
    pub escrow_xnt_account: Account<'info, TokenAccount>,
    #[account(mut, constraint = creator_xnt_account.mint == XNT_MINT && creator_xnt_account.owner == fair_launch.authority @ ErrorCode::InvalidTokenAccount)]
    pub creator_xnt_account: Account<'info, TokenAccount>,
    #[account(mut, constraint = platform_xnt_account.mint == XNT_MINT && platform_xnt_account.owner == platform_config.admin @ ErrorCode::InvalidTokenAccount)]
    pub platform_xnt_account: Account<'info, TokenAccount>,
    #[account(mut, constraint = platform_token_account.mint == token_mint.key() && platform_token_account.owner == platform_config.admin @ ErrorCode::InvalidTokenAccount)]
    pub platform_token_account: Account<'info, TokenAccount>,
    #[account(mut, constraint = burn_token_account.mint == token_mint.key() && burn_token_account.owner == fair_launch.key() @ ErrorCode::InvalidTokenAccount)]
    pub burn_token_account: Account<'info, TokenAccount>,
    /// Liquidity Lock program (pinned).
    /// CHECK: address-pinned executable
    #[account(executable, address = LOCK_PROGRAM_ID @ ErrorCode::InvalidLockProgram)]
    pub lock_program: UncheckedAccount<'info>,
    /// Lock record PDA owned by the lock program: seeds ["lock", mint, admin].
    /// CHECK: derived below
    #[account(mut, seeds = [b"lock", token_mint.key().as_ref(), admin.key().as_ref()], bump, seeds::program = LOCK_PROGRAM_ID)]
    pub lock: UncheckedAccount<'info>,
    /// New token account that will custody the locked tokens (fresh keypair, signs the tx).
    #[account(mut)]
    pub lock_token_account: Signer<'info>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct CreateXdexPool<'info> {
    #[account(mut, address = platform_config.admin @ ErrorCode::Unauthorized)]
    pub payer: Signer<'info>,
    #[account(seeds = [b"platform_config"], bump = platform_config.bump)]
    pub platform_config: Account<'info, PlatformConfig>,
    #[account(mut, seeds = [b"fair_launch", launch_token_mint.key().as_ref()], bump = fair_launch.bump)]
    pub fair_launch: Account<'info, FairLaunch>,
    #[account(mut, seeds = [b"grad_state", fair_launch.key().as_ref()], bump = grad_state.bump)]
    pub grad_state: Account<'info, GraduationState>,
    #[account(mut, address = fair_launch.token_mint @ ErrorCode::InvalidTokenAccount)]
    pub launch_token_mint: Account<'info, Mint>,
    /// CHECK: pinned
    #[account(address = XDEX_AMM_CONFIG @ ErrorCode::InvalidXdexProgram)]
    pub amm_config: UncheckedAccount<'info>,
    /// CHECK: xDEX authority PDA (validated by xDEX during CPI)
    pub xdex_authority: UncheckedAccount<'info>,
    /// CHECK: created by xDEX; ownership + mints verified after CPI
    #[account(mut)]
    pub pool_state: UncheckedAccount<'info>,
    /// CHECK: ordering/pair verified in handler
    pub token0_mint: UncheckedAccount<'info>,
    /// CHECK: ordering/pair verified in handler
    pub token1_mint: UncheckedAccount<'info>,
    /// CHECK: created by xDEX
    #[account(mut)]
    pub lp_mint: UncheckedAccount<'info>,
    #[account(mut, constraint = is_canonical_ata(&escrow_xnt_account.key(), &fair_launch.key(), &XNT_MINT) @ ErrorCode::InvalidTokenAccount)]
    pub escrow_xnt_account: Account<'info, TokenAccount>,
    #[account(mut, constraint = creator_token0.mint == token0_mint.key() && creator_token0.owner == payer.key() @ ErrorCode::InvalidTokenAccount)]
    pub creator_token0: Account<'info, TokenAccount>,
    #[account(mut, constraint = creator_token1.mint == token1_mint.key() && creator_token1.owner == payer.key() @ ErrorCode::InvalidTokenAccount)]
    pub creator_token1: Account<'info, TokenAccount>,
    /// CHECK: LP token account created by xDEX; verified + burned after CPI
    #[account(mut)]
    pub creator_lp_token: UncheckedAccount<'info>,
    /// CHECK: created by xDEX; reserves verified after CPI
    #[account(mut)]
    pub token0_vault: UncheckedAccount<'info>,
    /// CHECK: created by xDEX; reserves verified after CPI
    #[account(mut)]
    pub token1_vault: UncheckedAccount<'info>,
    /// CHECK: pinned xDEX pool-creation fee receiver
    #[account(mut, address = XDEX_CREATE_POOL_FEE @ ErrorCode::InvalidXdexProgram)]
    pub create_pool_fee: UncheckedAccount<'info>,
    /// CHECK: created by xDEX
    #[account(mut)]
    pub observation_state: UncheckedAccount<'info>,
    /// CHECK: pinned executable
    #[account(executable, address = XDEX_PROGRAM_ID @ ErrorCode::InvalidXdexProgram)]
    pub xdex_program: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    /// CHECK: associated token program
    #[account(address = anchor_spl::associated_token::ID)]
    pub associated_token_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct CreateTokenMetadata<'info> {
    #[account(mut, address = fair_launch.authority @ ErrorCode::Unauthorized)]
    pub creator: Signer<'info>,
    #[account(seeds = [b"fair_launch", token_mint.key().as_ref()], bump = fair_launch.bump)]
    pub fair_launch: Account<'info, FairLaunch>,
    #[account(address = fair_launch.token_mint @ ErrorCode::InvalidTokenAccount)]
    pub token_mint: Account<'info, Mint>,
    /// CHECK: canonical Metaplex metadata PDA ["metadata", program, mint]
    #[account(mut, seeds = [b"metadata", MPL_METADATA_ID.as_ref(), token_mint.key().as_ref()], bump, seeds::program = MPL_METADATA_ID)]
    pub metadata: UncheckedAccount<'info>,
    /// CHECK: pinned executable
    #[account(executable, address = MPL_METADATA_ID @ ErrorCode::InvalidXdexProgram)]
    pub metadata_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct MarkPoolCreated<'info> {
    #[account(mut, address = platform_config.admin @ ErrorCode::Unauthorized)]
    pub platform_authority: Signer<'info>,
    #[account(seeds = [b"platform_config"], bump = platform_config.bump)]
    pub platform_config: Account<'info, PlatformConfig>,
    #[account(mut, seeds = [b"fair_launch", fair_launch.token_mint.as_ref()], bump = fair_launch.bump)]
    pub fair_launch: Account<'info, FairLaunch>,
    /// CHECK: owner and mints verified in handler
    pub pool_state: UncheckedAccount<'info>,
}

// ===== STATE (v1 layouts unchanged) =====
#[account]
pub struct PlatformConfig {
    pub admin: Pubkey,
    
    // Current values
    pub mint_price: u64,
    pub target_xnt: u64,
    pub creation_fee: u64,
    
    // Safety limits
    pub min_mint_price: u64,
    pub max_mint_price: u64,
    pub min_target_xnt: u64,
    pub max_target_xnt: u64,
    pub min_creation_fee: u64,
    pub max_creation_fee: u64,
    
    pub bump: u8,
}

impl PlatformConfig {
    pub const LEN: usize = 
        32 + // admin
        8 + // mint_price
        8 + // target_xnt
        8 + // creation_fee
        8 + // min_mint_price
        8 + // max_mint_price
        8 + // min_target_xnt
        8 + // max_target_xnt
        8 + // min_creation_fee
        8 + // max_creation_fee
        1; // bump
}

#[account]
pub struct FairLaunch {
    pub authority: Pubkey,
    pub token_mint: Pubkey,
    pub name: String,
    pub symbol: String,
    
    // FIXED token distribution
    pub total_supply: u64,
    pub public_supply: u64,
    pub liquidity_supply: u64,
    pub platform_supply: u64,
    pub burn_supply: u64,
    
    // Economics from config
    pub mint_price: u64,
    pub target_xnt: u64,
    pub max_per_wallet: u64,
    
    // FIXED revenue splits
    pub creator_xnt_percent: u8,
    pub platform_xnt_percent: u8,
    pub pool_xnt_percent: u8,
    
    // State
    pub total_minted: u64,
    pub xnt_collected: u64,
    pub graduated: bool,
    pub pool_created: bool,
    pub xdex_pool_address: Option<Pubkey>,
    pub bump: u8,
}

impl FairLaunch {
    pub const LEN: usize = 
        32 + // authority
        32 + // token_mint
        (4 + 32) + // name
        (4 + 10) + // symbol
        8 + // total_supply
        8 + // public_supply
        8 + // liquidity_supply
        8 + // platform_supply
        8 + // burn_supply
        8 + // mint_price
        8 + // target_xnt
        8 + // max_per_wallet
        1 + // creator_xnt_percent
        1 + // platform_xnt_percent
        1 + // pool_xnt_percent
        8 + // total_minted
        8 + // xnt_collected
        1 + // graduated
        1 + // pool_created
        (1 + 32) + // xdex_pool_address
        1; // bump
}

#[account]
pub struct UserMints {
    pub user: Pubkey,
    pub fair_launch: Pubkey,
    pub amount_minted: u64,
    pub total_spent: u64,
}

impl UserMints {
    pub const LEN: usize = 32 + 32 + 8 + 8;
}

// ===== EVENTS =====

#[event]
pub struct ConfigUpdatedEvent {
    pub admin: Pubkey,
    pub mint_price: u64,
    pub target_xnt: u64,
    pub creation_fee: u64,
    pub timestamp: i64,
}

#[event]
pub struct GraduationEvent {
    pub token_mint: Pubkey,
    pub total_xnt: u64,
    pub creator: Pubkey,
    pub timestamp: i64,
}

#[event]
pub struct PoolReadyEvent {
    pub token_mint: Pubkey,
    pub pool_xnt: u64,
    pub pool_tokens: u64,
    pub creator: Pubkey,
    pub platform_token_unlock_time: i64,
    pub timestamp: i64,
}

#[event]
pub struct PoolCreatedEvent {
    pub token_mint: Pubkey,
    pub pool_address: Pubkey,
    pub timestamp: i64,
}

// ===== ERRORS =====

#[account]
pub struct GraduationState {
    pub fair_launch: Pubkey,
    pub payout_executed: bool,
    pub platform_locked: bool,
    pub pool_seeded: bool,
    pub lp_burned: bool,
    pub bump: u8,
}
impl GraduationState {
    pub const LEN: usize = 32 + 1 + 1 + 1 + 1 + 1;
}

#[error_code]
pub enum ErrorCode {
    #[msg("Unauthorized - Admin only")]
    Unauthorized,
    #[msg("Mint price out of allowed range")]
    PriceOutOfRange,
    #[msg("Target XNT out of allowed range")]
    TargetOutOfRange,
    #[msg("Creation fee out of allowed range")]
    FeeOutOfRange,
    #[msg("Invalid max per wallet (must be 1,000-100,000)")]
    InvalidMaxPerWallet,
    #[msg("Token name too long (max 32 chars)")]
    NameTooLong,
    #[msg("Token symbol too long (max 10 chars)")]
    SymbolTooLong,
    #[msg("Token already graduated")]
    AlreadyGraduated,
    #[msg("Insufficient supply available")]
    InsufficientSupply,
    #[msg("Exceeds wallet limit")]
    ExceedsWalletLimit,
    #[msg("Not ready to graduate")]
    NotReadyToGraduate,
    #[msg("Not graduated yet")]
    NotGraduated,
    #[msg("Already processed")]
    AlreadyProcessed,
    #[msg("Invalid amount")]
    InvalidAmount,
    #[msg("Math overflow")]
    MathOverflow,
    #[msg("Invalid token account (owner, mint or address mismatch)")]
    InvalidTokenAccount,
    #[msg("Invalid xDEX program or account")]
    InvalidXdexProgram,
    #[msg("Invalid lock program")]
    InvalidLockProgram,
    #[msg("Graduation payout already executed")]
    PayoutAlreadyExecuted,
    #[msg("Graduation payout must run before pool creation")]
    PayoutNotExecuted,
    #[msg("Invalid safety limit range")]
    InvalidLimitRange,
    #[msg("Mints must be ordered token0 < token1")]
    InvalidMintOrder,
    #[msg("Pool verification failed")]
    PoolVerificationFailed,
    #[msg("Metadata URI too long (max 200)")]
    UriTooLong,
}
